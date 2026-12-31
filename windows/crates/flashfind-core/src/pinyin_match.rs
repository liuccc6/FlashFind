//! High-performance offline Chinese Pinyin + English CamelCase/Fuzzy matcher.
//! Zero-allocation ASCII fast-path; CJK heteronym full-pinyin & initials matching
//! with exact UTF-8 character index highlighting.

use pinyin::ToPinyinMulti;

#[derive(Debug, Clone)]
pub struct MatchOutcome {
    pub score: i32,
    /// Character indices (0-based Unicode scalar index in `name`) that matched.
    pub match_indices: Vec<u16>,
}

/// Returns true if `s` contains any CJK Unified Ideograph.
#[inline]
pub fn contains_cjk(s: &str) -> bool {
    s.chars().any(is_cjk)
}

#[inline]
pub fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF)
}

/// Ultra-fast allocation-free score-only check for scanning 1M+ entries.
/// Only computes highlight `match_indices` later for the final Top 80 results!
#[inline]
pub fn match_score_only(name: &str, token_lower: &str, has_cjk: bool) -> Option<i32> {
    if token_lower.is_empty() {
        return Some(0);
    }
    // Ultra-fast pure-ASCII zero-allocation substring path
    if name.is_ascii() && token_lower.is_ascii() {
        let nb = name.as_bytes();
        let tb = token_lower.as_bytes();
        if tb.len() <= nb.len() {
            let first = tb[0];
            let max_start = nb.len() - tb.len();
            for start in 0..=max_start {
                if nb[start].to_ascii_lowercase() != first {
                    continue;
                }
                let mut ok = true;
                for j in 1..tb.len() {
                    if nb[start + j].to_ascii_lowercase() != tb[j] {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    return Some(compute_substring_score(nb, start, tb.len()));
                }
            }
        }
        // Single char: don't run subsequence
        if tb.len() < 2 {
            return None;
        }
    }
    match_name_or_pinyin(name, token_lower, has_cjk).map(|m| m.score)
}

/// Matches a single lowercased query token against a filename (`name`),
/// returning match score + character highlight indices if matched.
pub fn match_name_or_pinyin(name: &str, token_lower: &str, has_cjk: bool) -> Option<MatchOutcome> {
    if token_lower.is_empty() {
        return Some(MatchOutcome {
            score: 0,
            match_indices: Vec::new(),
        });
    }

    // 1. Fast direct substring match (handles Chinese exact, English exact/prefix/substring)
    if let Some(m) = direct_substring_match(name, token_lower) {
        return Some(m);
    }

    // 2. Chinese Pinyin matching (full pinyin / initials / heteronym / mixed ASCII+Pinyin)
    if has_cjk && token_lower.is_ascii() {
        if let Some(m) = pinyin_match(name, token_lower) {
            return Some(m);
        }
    }

    // 3. Subsequence fuzzy match (e.g. `sfc` -> `SoftwareFileConfig`, `26fp` -> `2026_file_plan`)
    fuzzy_subsequence_match(name, token_lower)
}

fn direct_substring_match(name: &str, token_lower: &str) -> Option<MatchOutcome> {
    // Fast pure-ASCII path with zero allocations
    if name.is_ascii() && token_lower.is_ascii() {
        let nb = name.as_bytes();
        let tb = token_lower.as_bytes();
        if tb.len() > nb.len() {
            return None;
        }
        let first = tb[0];
        let max_start = nb.len() - tb.len();
        for start in 0..=max_start {
            if nb[start].to_ascii_lowercase() != first {
                continue;
            }
            let mut ok = true;
            for j in 1..tb.len() {
                if nb[start + j].to_ascii_lowercase() != tb[j] {
                    ok = false;
                    break;
                }
            }
            if ok {
                let score = compute_substring_score(nb, start, tb.len());
                let indices = (start..start + tb.len()).map(|i| i as u16).collect();
                return Some(MatchOutcome {
                    score,
                    match_indices: indices,
                });
            }
        }
        return None;
    }

    // General Unicode case-insensitive match
    let name_chars: Vec<char> = name.chars().collect();
    let name_lower: Vec<char> = name_chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let tok_chars: Vec<char> = token_lower.chars().collect();
    if tok_chars.len() > name_lower.len() {
        return None;
    }
    let max_start = name_lower.len() - tok_chars.len();
    for start in 0..=max_start {
        if name_lower[start..start + tok_chars.len()] == tok_chars[..] {
            let mut score = 480;
            if start == 0 {
                score += 180;
                if tok_chars.len() == name_lower.len() {
                    score += 220; // exact full filename match
                } else if name_lower.get(tok_chars.len()) == Some(&'.') {
                    score += 180; // exact stem match
                }
            } else if is_word_sep_char(name_chars[start - 1]) {
                score += 90;
            }
            // Prefer shorter filenames when match length is equal
            score -= (name_lower.len().saturating_sub(tok_chars.len())).min(60) as i32;
            let indices = (start..start + tok_chars.len()).map(|i| i as u16).collect();
            return Some(MatchOutcome {
                score,
                match_indices: indices,
            });
        }
    }
    None
}

#[inline]
fn compute_substring_score(nb: &[u8], start: usize, len: usize) -> i32 {
    let mut score = 480;
    if start == 0 {
        score += 180;
        if len == nb.len() {
            score += 220; // exact filename
        } else if nb.get(len) == Some(&b'.') {
            score += 180; // exact stem
        }
    } else if is_word_sep_byte(nb[start - 1]) || (nb[start].is_ascii_uppercase() && nb[start - 1].is_ascii_lowercase()) {
        score += 95;
    }
    score -= (nb.len().saturating_sub(len)).min(60) as i32;
    score
}

#[inline]
fn is_word_sep_byte(b: u8) -> bool {
    matches!(b, b' ' | b'_' | b'-' | b'.' | b'\\' | b'/' | b'(' | b'[')
}

#[inline]
fn is_word_sep_char(c: char) -> bool {
    c.is_whitespace() || matches!(c, '_' | '-' | '.' | '\\' | '/' | '(' | '[' | '（' | '【' | '、')
}

/// Pinyin matching supporting:
/// - Full pinyin: `fapiao` -> `发票`, `yinhang` -> `银行`
/// - Initials: `dzfp` -> `电子发票`
/// - Mixed initials + full + ASCII/digits: `2026fp` -> `2026发票`, `dzfapiao` -> `电子发票`
/// - Heteronyms (multi-pronunciation characters like `行`: `xing`/`hang`, `重`: `zhong`/`chong`)
fn pinyin_match(name: &str, token_lower: &str) -> Option<MatchOutcome> {
    let tb = token_lower.as_bytes();
    if tb.is_empty() || tb.len() > 48 {
        return None;
    }

    // Build per-character candidate pinyin slices (at most 4 readings per CJK char)
    let mut char_readings: Vec<SmallReadings> = Vec::with_capacity(name.chars().count());
    for c in name.chars() {
        if is_cjk(c) {
            let mut readings = SmallReadings::new();
            if let Some(multi) = c.to_pinyin_multi() {
                for py in multi {
                    let plain = py.plain();
                    if !readings.contains(plain) {
                        readings.push(plain);
                    }
                }
            }
            char_readings.push(readings);
        } else {
            char_readings.push(SmallReadings::ascii(c.to_ascii_lowercase()));
        }
    }

    let n = char_readings.len();
    if n == 0 {
        return None;
    }

    // Try contiguous/skip-friendly DP from each starting character in `name`
    let mut best: Option<MatchOutcome> = None;
    let mut matched = Vec::with_capacity(tb.len());

    for start in 0..n {
        // Quick pruning: start char must match tb[0] either as ascii or first letter of a reading
        if !char_readings[start].starts_with_byte(tb[0]) {
            continue;
        }
        matched.clear();
        if let Some(score) = match_pinyin_from(&char_readings, start, tb, 0, &mut matched, true) {
            let mut total = score;
            if start == 0 {
                total += 120;
            }
            // Prefer shorter names and fewer gaps
            total -= (n.saturating_sub(matched.len())).min(50) as i32;
            if best.as_ref().map_or(true, |b| total > b.score) {
                best = Some(MatchOutcome {
                    score: total,
                    match_indices: matched.clone(),
                });
            }
        }
    }

    best
}

struct SmallReadings {
    ascii_byte: u8,
    slices: [&'static str; 4],
    count: u8,
}

impl SmallReadings {
    fn new() -> Self {
        Self {
            ascii_byte: 0,
            slices: [""; 4],
            count: 0,
        }
    }

    fn ascii(c: char) -> Self {
        Self {
            ascii_byte: if c.is_ascii() { c as u8 } else { 0 },
            slices: [""; 4],
            count: 0,
        }
    }

    fn push(&mut self, s: &'static str) {
        if (self.count as usize) < 4 {
            self.slices[self.count as usize] = s;
            self.count += 1;
        }
    }

    fn contains(&self, s: &str) -> bool {
        (0..self.count as usize).any(|i| self.slices[i] == s)
    }

    fn starts_with_byte(&self, b: u8) -> bool {
        if self.count == 0 {
            return self.ascii_byte != 0 && self.ascii_byte == b;
        }
        (0..self.count as usize).any(|i| self.slices[i].as_bytes().first() == Some(&b))
    }
}

fn match_pinyin_from(
    chars: &[SmallReadings],
    ci: usize,
    tb: &[u8],
    ti: usize,
    matched: &mut Vec<u16>,
    contiguous_so_far: bool,
) -> Option<i32> {
    if ti >= tb.len() {
        return Some(if contiguous_so_far { 460 } else { 370 });
    }
    if ci >= chars.len() {
        return None;
    }

    let r = &chars[ci];
    if r.count > 0 {
        // CJK character: try longest full/prefix pinyin match first, then initial-only match
        let rem = &tb[ti..];
        for idx in 0..r.count as usize {
            let py = r.slices[idx].as_bytes();
            if py.is_empty() || py[0] != rem[0] {
                continue;
            }
            // Case A: Full pinyin matches `rem` prefix (or `rem` is a prefix of `py` at the very end)
            if rem.len() >= py.len() && &rem[..py.len()] == py {
                matched.push(ci as u16);
                if let Some(sub) = match_pinyin_from(chars, ci + 1, tb, ti + py.len(), matched, contiguous_so_far) {
                    return Some(sub + 35);
                }
                matched.pop();
            } else if rem.len() < py.len() && &py[..rem.len()] == rem {
                // Prefix of last syllable (e.g. `fap` matching `发票`)
                matched.push(ci as u16);
                return Some(if contiguous_so_far { 470 } else { 385 });
            }
            // Case B: Initial-only match (e.g. `f` of `fa` -> next char `p` of `piao`)
            if py.len() > 1 {
                matched.push(ci as u16);
                if let Some(sub) = match_pinyin_from(chars, ci + 1, tb, ti + 1, matched, contiguous_so_far) {
                    return Some(sub + 20);
                }
                matched.pop();
            }
        }
    } else if r.ascii_byte != 0 && r.ascii_byte == tb[ti] {
        matched.push(ci as u16);
        if let Some(sub) = match_pinyin_from(chars, ci + 1, tb, ti + 1, matched, contiguous_so_far) {
            return Some(sub + 25);
        }
        matched.pop();
    }

    // Allow skipping up to a few separator/intermediate characters (for acronym jumps like `jsb` -> `记事本` or `wx_fp`)
    // Only skip after matching at least 1 char to avoid exponential blowup
    if ti > 0 && ci + 1 < chars.len() {
        // Limit skip window to next 6 chars
        let limit = (ci + 7).min(chars.len());
        for next_ci in (ci + 1)..limit {
            if chars[next_ci].starts_with_byte(tb[ti]) {
                if let Some(sub) = match_pinyin_from(chars, next_ci, tb, ti, matched, false) {
                    return Some(sub - ((next_ci - ci) as i32 * 6));
                }
            }
        }
    }

    None
}

/// Fuzzy subsequence matcher prioritizing CamelCase & word-boundary acronyms
/// (e.g. `sfc` -> `SoftwareFileConfig` picks indices `[0, 8, 12]` instead of mid-word `f`).
fn fuzzy_subsequence_match(name: &str, token_lower: &str) -> Option<MatchOutcome> {
    let tok: Vec<char> = token_lower.chars().collect();
    if tok.len() < 2 {
        return None;
    }
    let name_chars: Vec<char> = name.chars().collect();
    if tok.len() > name_chars.len() {
        return None;
    }

    // 1. First try pure word-boundary / CamelCase acronym match (highest quality fuzzy match)
    let mut boundary_indices = Vec::with_capacity(tok.len());
    let mut ti = 0;
    for (ni, &nc) in name_chars.iter().enumerate() {
        let is_boundary = ni == 0
            || is_word_sep_char(name_chars[ni - 1])
            || (nc.is_uppercase() && name_chars[ni - 1].is_lowercase());
        if !is_boundary {
            continue;
        }
        let nl = nc.to_lowercase().next().unwrap_or(nc);
        if nl == tok[ti] {
            boundary_indices.push(ni as u16);
            ti += 1;
            if ti == tok.len() {
                let score = 390 + (tok.len() as i32 * 24)
                    - (name_chars.len().saturating_sub(tok.len())).min(50) as i32;
                return Some(MatchOutcome {
                    score,
                    match_indices: boundary_indices,
                });
            }
        }
    }

    // 2. General subsequence fallback
    let mut indices = Vec::with_capacity(tok.len());
    let mut ti = 0;
    let mut score = 260i32;
    let mut prev_match: Option<usize> = None;

    for (ni, &nc) in name_chars.iter().enumerate() {
        let nl = nc.to_lowercase().next().unwrap_or(nc);
        if nl == tok[ti] {
            let is_boundary = ni == 0
                || is_word_sep_char(name_chars[ni - 1])
                || (nc.is_uppercase() && name_chars[ni - 1].is_lowercase());
            if is_boundary {
                score += 42;
            }
            if let Some(prev) = prev_match {
                if ni == prev + 1 {
                    score += 24;
                } else {
                    score -= ((ni - prev - 1) as i32).min(15) * 4;
                }
            } else if ni == 0 {
                score += 35;
            }
            indices.push(ni as u16);
            prev_match = Some(ni);
            ti += 1;
            if ti == tok.len() {
                return Some(MatchOutcome {
                    score: score.max(80),
                    match_indices: indices,
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_chinese_pinyin_full_and_initials() {
        let m1 = match_name_or_pinyin("2026电子发票报销单.pdf", "dzfp", true).unwrap();
        assert_eq!(m1.match_indices, vec![4, 5, 6, 7]);

        let m2 = match_name_or_pinyin("2026电子发票报销单.pdf", "fapiao", true).unwrap();
        assert_eq!(m2.match_indices, vec![6, 7]);

        let m3 = match_name_or_pinyin("中国银行账单.xlsx", "zgyh", true).unwrap();
        assert_eq!(m3.match_indices, vec![0, 1, 2, 3]);

        let m4 = match_name_or_pinyin("2026电子发票.pdf", "2026dz", true).unwrap();
        assert_eq!(m4.match_indices, vec![0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn matches_english_camelcase_fuzzy() {
        let m = match_name_or_pinyin("SoftwareFileConfig.toml", "sfc", false).unwrap();
        assert_eq!(m.match_indices, vec![0, 8, 12]);
        assert!(m.score > 250);
    }
}
