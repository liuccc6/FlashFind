//! Everything / Listary-grade offline advanced query parser.
//!
//! When `advanced_enabled == true`, supports:
//! - Boolean AND (space) and OR (`|` / `OR`), e.g. `合同 | 协议`, `ext:jpg | ext:png`
//! - Exact quoted phrases: `"工作 总结"`
//! - Wildcards: `*` and `?`, e.g. `2026*.pdf`, `report_202?.docx`
//! - Regular expressions: `regex:^2026.*(发票|账单)\.pdf$` or `re:...`
//! - Exact full filename match: `exact:README.md` or `wfn:README.md`
//! - Extension & type filters: `ext:pdf;docx`, `*.mp4`, `doc:`, `img:`, `vid:`, `aud:`, `zip:`, `app:`, `code:`, `folder:`, `file:`
//! - Path matching: `path:weixin`, `docs/合同`
//! - Modified date filters: `dm:today`, `dm:yesterday`, `dm:7d`, `dm:30d`, `dm:thisweek`, `dm:thismonth`, `dm:2026`, `dm:2026-12`, `dm:>2026-12-01`
//! - Size filters & ranges: `size:>10mb`, `size:<500kb`, `size:1mb..50mb`, `size:empty`, `size:large`, `size:huge`
//! - Exclusions: `!node_modules`, `!*.tmp`
//!
//! When `advanced_enabled == false`, treats whitespace-separated tokens strictly as plain
//! filename/Pinyin search terms with zero special-character surprises.

use crate::index::FileCategory;
use regex::Regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeFilter {
    Today,
    Yesterday,
    WithinDays(u32),
    /// Inclusive Unix timestamp range `[min_secs, max_secs]`.
    Range(u32, u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeFilter {
    GreaterThan(u64),
    LessThan(u64),
    Between(u64, u64),
    Empty,
}

#[derive(Debug, Clone)]
pub enum NameMatcher {
    /// Normal substring / Pinyin / CamelCase fuzzy term (lowercased).
    Normal(String),
    /// Quoted exact contiguous substring (case-insensitive, no fuzzy/pinyin split).
    ExactPhrase(String),
    /// Full filename exact match (`exact:README.md`).
    ExactFilename(String),
    /// Glob wildcard (`*` / `?`) compiled to case-insensitive Regex.
    Wildcard { raw: String, regex: Regex },
    /// User-supplied regex (`regex:...` / `re:...`).
    Regex { raw: String, regex: Regex },
}

#[derive(Debug, Clone, Default)]
pub struct QueryBranch {
    /// Name matchers (ANDed within a branch).
    pub name_matchers: Vec<NameMatcher>,
    /// Terms that must match anywhere in the full path (for `path:...` or `dir/file`).
    pub path_terms: Vec<String>,
    /// Excluded substrings (from `!term`).
    pub exclude_terms: Vec<String>,
    /// Allowed extensions (lowercase without dot, e.g. `["pdf", "docx"]`).
    pub extensions: Vec<String>,
    pub only_dirs: bool,
    pub only_files: bool,
    pub category: Option<FileCategory>,
    pub only_apps: bool,
    pub time_filter: Option<TimeFilter>,
    pub size_filter: Option<SizeFilter>,
}

impl QueryBranch {
    pub fn is_empty(&self) -> bool {
        self.name_matchers.is_empty()
            && self.path_terms.is_empty()
            && self.exclude_terms.is_empty()
            && self.extensions.is_empty()
            && !self.only_dirs
            && !self.only_files
            && self.category.is_none()
            && !self.only_apps
            && self.time_filter.is_none()
            && self.size_filter.is_none()
    }

    pub fn has_text_terms(&self) -> bool {
        !self.name_matchers.is_empty() || !self.path_terms.is_empty()
    }
}

#[derive(Debug, Clone, Default)]
pub struct ParsedQuery {
    pub raw: String,
    /// OR-separated branches (e.g. `a b | c d` -> `[Branch(a AND b), Branch(c AND d)]`).
    pub branches: Vec<QueryBranch>,
}

impl ParsedQuery {
    pub fn is_empty(&self) -> bool {
        self.branches.is_empty() || self.branches.iter().all(|b| b.is_empty())
    }

    pub fn has_any_text_terms(&self) -> bool {
        self.branches.iter().any(|b| b.has_text_terms())
    }
}

/// Parses a search string with full advanced syntax enabled (backwards compatible default).
pub fn parse_query(input: &str) -> ParsedQuery {
    parse_query_with_mode(input, true)
}

/// Parses a search string, optionally disabling advanced syntax so all tokens act as literal/Pinyin terms.
pub fn parse_query_with_mode(input: &str, advanced_enabled: bool) -> ParsedQuery {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return ParsedQuery {
            raw: String::new(),
            branches: Vec::new(),
        };
    }

    if !advanced_enabled {
        let mut branch = QueryBranch::default();
        for tok in trimmed.split_whitespace() {
            let t = tok.trim();
            if !t.is_empty() {
                branch.name_matchers.push(NameMatcher::Normal(t.to_lowercase()));
            }
        }
        return ParsedQuery {
            raw: trimmed.to_string(),
            branches: vec![branch],
        };
    }

    let raw_branches = split_or_branches(trimmed);
    let mut branches = Vec::with_capacity(raw_branches.len());
    for raw_b in raw_branches {
        let b = parse_single_branch(&raw_b);
        if !b.is_empty() {
            branches.push(b);
        }
    }

    ParsedQuery {
        raw: trimmed.to_string(),
        branches,
    }
}

/// Splits by top-level `|` or standalone ` OR ` outside quotes and outside `regex:` expressions.
fn split_or_branches(input: &str) -> Vec<String> {
    // If input starts with regex:, don't split regex alternation `|`!
    let lower = input.to_lowercase();
    if lower.starts_with("regex:") || lower.starts_with("re:") {
        return vec![input.to_string()];
    }

    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut in_regex_tok = false;
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            in_quotes = !in_quotes;
            cur.push(c);
            i += 1;
            continue;
        }
        if !in_quotes {
            if c.is_whitespace() {
                in_regex_tok = false;
                // Check standalone ` OR `
                if i + 4 <= chars.len()
                    && chars[i + 1] == 'O'
                    && chars[i + 2] == 'R'
                    && (i + 3 == chars.len() || chars[i + 3].is_whitespace())
                {
                    if !cur.trim().is_empty() {
                        out.push(cur.trim().to_string());
                        cur.clear();
                    }
                    i += 3;
                    continue;
                }
            } else if cur.is_empty() || cur.ends_with(char::is_whitespace) {
                let rem: String = chars[i..].iter().take(6).collect();
                let rem_l = rem.to_lowercase();
                if rem_l.starts_with("regex:") || rem_l.starts_with("re:") {
                    in_regex_tok = true;
                }
            }

            if c == '|' && !in_regex_tok {
                if !cur.trim().is_empty() {
                    out.push(cur.trim().to_string());
                    cur.clear();
                }
                i += 1;
                continue;
            }
        }
        cur.push(c);
        i += 1;
    }

    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    if out.is_empty() {
        out.push(input.to_string());
    }
    out
}

/// Tokenizes a single AND branch while preserving `"quoted phrases"`.
fn tokenize_preserving_quotes(s: &str) -> Vec<(String, bool)> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut was_quoted = false;

    for ch in s.chars() {
        if ch == '"' {
            if in_quotes {
                if !cur.is_empty() {
                    tokens.push((std::mem::take(&mut cur), true));
                }
                in_quotes = false;
                was_quoted = false;
            } else {
                if !cur.is_empty() {
                    tokens.push((std::mem::take(&mut cur), false));
                }
                in_quotes = true;
                was_quoted = true;
            }
        } else if ch.is_whitespace() && !in_quotes {
            if !cur.is_empty() {
                tokens.push((std::mem::take(&mut cur), was_quoted));
                was_quoted = false;
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        tokens.push((cur, was_quoted));
    }
    tokens
}

fn parse_single_branch(input: &str) -> QueryBranch {
    let mut q = QueryBranch::default();

    for (raw_tok, is_quoted) in tokenize_preserving_quotes(input) {
        let tok = raw_tok.trim();
        if tok.is_empty() {
            continue;
        }
        let lower = tok.to_lowercase();

        // Quoted exact contiguous phrase (`"工作 总结"`)
        if is_quoted {
            q.name_matchers.push(NameMatcher::ExactPhrase(lower));
            continue;
        }

        // Exclusion `!something`
        if let Some(excl) = lower.strip_prefix('!') {
            let cleaned = excl.trim_start_matches('*');
            if !cleaned.is_empty() {
                q.exclude_terms.push(cleaned.to_string());
            }
            continue;
        }

        // Regex filter (`regex:...` or `re:...`, preserving case flags inside pattern)
        if let Some(pat) = tok
            .strip_prefix("regex:")
            .or_else(|| tok.strip_prefix("REGEX:"))
            .or_else(|| tok.strip_prefix("re:"))
            .or_else(|| tok.strip_prefix("RE:"))
        {
            if !pat.is_empty() {
                let ci_pat = if pat.starts_with("(?") {
                    pat.to_string()
                } else {
                    format!("(?i){pat}")
                };
                if let Ok(re) = Regex::new(&ci_pat) {
                    q.name_matchers.push(NameMatcher::Regex {
                        raw: pat.to_string(),
                        regex: re,
                    });
                }
            }
            continue;
        }

        // Exact full filename match (`exact:README.md` or `wfn:README.md`)
        if let Some(rest) = lower
            .strip_prefix("exact:")
            .or_else(|| lower.strip_prefix("wfn:"))
        {
            if !rest.is_empty() {
                q.name_matchers
                    .push(NameMatcher::ExactFilename(rest.to_string()));
            }
            continue;
        }

        // Explicit path filter (`path:weixin`)
        if let Some(rest) = lower.strip_prefix("path:") {
            if !rest.is_empty() {
                q.path_terms.push(rest.replace('/', "\\"));
            }
            continue;
        }

        // Extension filter (`ext:pdf;docx`)
        if let Some(rest) = lower.strip_prefix("ext:") {
            for ext in rest.split(|c| c == ';' || c == ',') {
                let e = ext.trim().trim_start_matches('.');
                if !e.is_empty() {
                    q.extensions.push(e.to_string());
                }
            }
            continue;
        }

        // Date modified filter (`dm:today`, `dm:7d`, `dm:2026`, `dm:2026-12`, `dm:>2026-12-01`)
        if let Some(rest) = lower.strip_prefix("dm:") {
            if let Some(tf) = parse_time_filter(rest) {
                q.time_filter = Some(tf);
            }
            continue;
        }

        // Size filter (`size:>10mb`, `size:<500kb`, `size:1mb..50mb`, `size:empty`, `size:large`)
        if let Some(rest) = lower.strip_prefix("size:") {
            if let Some(sf) = parse_size_filter(rest) {
                q.size_filter = Some(sf);
            }
            continue;
        }

        // Category/type prefixes (`doc:`, `img:`, `folder:`, `app:`, etc.)
        if let Some((prefix, rest)) = lower.split_once(':') {
            let handled = match prefix {
                "folder" | "dir" | "d" => {
                    q.only_dirs = true;
                    true
                }
                "file" | "f" => {
                    q.only_files = true;
                    true
                }
                "doc" | "docs" => {
                    q.category = Some(FileCategory::Document);
                    q.only_files = true;
                    true
                }
                "img" | "pic" | "image" => {
                    q.category = Some(FileCategory::Image);
                    q.only_files = true;
                    true
                }
                "vid" | "video" => {
                    q.category = Some(FileCategory::Video);
                    q.only_files = true;
                    true
                }
                "aud" | "audio" | "music" => {
                    q.category = Some(FileCategory::Audio);
                    q.only_files = true;
                    true
                }
                "zip" | "arc" | "archive" => {
                    q.category = Some(FileCategory::Archive);
                    q.only_files = true;
                    true
                }
                "app" | "apps" => {
                    q.only_apps = true;
                    true
                }
                "code" => {
                    q.category = Some(FileCategory::Code);
                    q.only_files = true;
                    true
                }
                _ => false,
            };
            if handled {
                if !rest.is_empty() {
                    push_term_or_wildcard(&mut q, rest);
                }
                continue;
            }
        }

        // Pure extension wildcard (`*.pdf`)
        if let Some(ext) = lower.strip_prefix("*.") {
            if !ext.is_empty()
                && !ext.contains('*')
                && !ext.contains('?')
                && !ext.contains('\\')
                && !ext.contains('/')
            {
                q.extensions.push(ext.to_string());
                continue;
            }
        }

        // Path-segmented term (`docs/合同` or `d:\proj`)
        if lower.contains('\\') || lower.contains('/') {
            let normalized = lower.replace('/', "\\");
            let parts: Vec<&str> = normalized.split('\\').filter(|p| !p.is_empty()).collect();
            if parts.len() >= 2 {
                let trailing_slash = normalized.ends_with('\\');
                if trailing_slash {
                    for p in parts {
                        q.path_terms.push(p.to_string());
                    }
                } else {
                    for &p in &parts[..parts.len() - 1] {
                        q.path_terms.push(p.to_string());
                    }
                    push_term_or_wildcard(&mut q, parts[parts.len() - 1]);
                }
            } else if let Some(single) = parts.first() {
                q.path_terms.push((*single).to_string());
            }
            continue;
        }

        push_term_or_wildcard(&mut q, &lower);
    }

    q
}

fn push_term_or_wildcard(q: &mut QueryBranch, term_lower: &str) {
    if term_lower.contains('*') || term_lower.contains('?') {
        if let Some(re) = compile_wildcard_regex(term_lower) {
            q.name_matchers.push(NameMatcher::Wildcard {
                raw: term_lower.to_string(),
                regex: re,
            });
            return;
        }
    }
    q.name_matchers
        .push(NameMatcher::Normal(term_lower.to_string()));
}

fn compile_wildcard_regex(glob: &str) -> Option<Regex> {
    let mut pat = String::from("(?i)^");
    for ch in glob.chars() {
        match ch {
            '*' => pat.push_str(".*"),
            '?' => pat.push('.'),
            _ => pat.push_str(&regex::escape(&ch.to_string())),
        }
    }
    pat.push('$');
    Regex::new(&pat).ok()
}

fn parse_time_filter(rest: &str) -> Option<TimeFilter> {
    match rest {
        "today" | "1d" | "今天" => Some(TimeFilter::Today),
        "yesterday" | "昨天" => Some(TimeFilter::Yesterday),
        "thisweek" | "week" | "7d" => Some(TimeFilter::WithinDays(7)),
        "thismonth" | "month" | "30d" => Some(TimeFilter::WithinDays(30)),
        "thisyear" | "year" | "365d" => Some(TimeFilter::WithinDays(365)),
        _ => {
            if let Some(days) = rest.strip_suffix('d').and_then(|d| d.parse::<u32>().ok()) {
                return Some(TimeFilter::WithinDays(days));
            }
            if let Some(after) = rest.strip_prefix('>') {
                let (s, _) = parse_ymd_bounds(after)?;
                return Some(TimeFilter::Range(s, u32::MAX));
            }
            if let Some(before) = rest.strip_prefix('<') {
                let (_, e) = parse_ymd_bounds(before)?;
                return Some(TimeFilter::Range(0, e));
            }
            if let Some((a, b)) = rest.split_once("..") {
                let (s, _) = parse_ymd_bounds(a)?;
                let (_, e) = parse_ymd_bounds(b)?;
                return Some(TimeFilter::Range(s, e));
            }
            let (s, e) = parse_ymd_bounds(rest)?;
            Some(TimeFilter::Range(s, e))
        }
    }
}

/// Parses `YYYY`, `YYYY-MM`, or `YYYY-MM-DD` into `[start_unix_secs, end_unix_secs]` (UTC+8 local day).
fn parse_ymd_bounds(s: &str) -> Option<(u32, u32)> {
    let parts: Vec<&str> = s.trim().split('-').collect();
    let y: i32 = parts.first()?.parse().ok()?;
    if !(1970..=2100).contains(&y) {
        return None;
    }
    match parts.len() {
        1 => {
            let start = ymd_to_unix(y, 1, 1);
            let end = ymd_to_unix(y + 1, 1, 1).saturating_sub(1);
            Some((start, end))
        }
        2 => {
            let m: u32 = parts[1].parse().ok()?;
            if !(1..=12).contains(&m) {
                return None;
            }
            let start = ymd_to_unix(y, m, 1);
            let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
            let end = ymd_to_unix(ny, nm, 1).saturating_sub(1);
            Some((start, end))
        }
        3 => {
            let m: u32 = parts[1].parse().ok()?;
            let d: u32 = parts[2].parse().ok()?;
            if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
                return None;
            }
            let start = ymd_to_unix(y, m, d);
            Some((start, start.saturating_add(86399)))
        }
        _ => None,
    }
}

fn ymd_to_unix(y: i32, m: u32, d: u32) -> u32 {
    // Howard Hinnant days_from_civil, shifted -8h for Asia/Shanghai local midnight
    let y_adj = (y as i64) - if m <= 2 { 1 } else { 0 };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = (y_adj - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + (d as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + (doe as i64) - 719468;
    let secs = (days * 86400 - 8 * 3600).max(0);
    secs.min(u32::MAX as i64) as u32
}

fn parse_size_filter(s: &str) -> Option<SizeFilter> {
    match s {
        "empty" | "0" => return Some(SizeFilter::Empty),
        "tiny" => return Some(SizeFilter::LessThan(10 * 1024)),
        "small" => return Some(SizeFilter::Between(10 * 1024, 1024 * 1024)),
        "medium" => return Some(SizeFilter::Between(1024 * 1024, 16 * 1024 * 1024)),
        "large" => return Some(SizeFilter::Between(16 * 1024 * 1024, 128 * 1024 * 1024)),
        "huge" => return Some(SizeFilter::GreaterThan(128 * 1024 * 1024)),
        _ => {}
    }

    if let Some((a, b)) = s.split_once("..") {
        let lo = parse_byte_amount(a)?;
        let hi = parse_byte_amount(b)?;
        return Some(SizeFilter::Between(lo.min(hi), lo.max(hi)));
    }

    let (gt, rest) = if let Some(r) = s.strip_prefix(">=") {
        (true, r)
    } else if let Some(r) = s.strip_prefix("<=") {
        (false, r)
    } else if let Some(r) = s.strip_prefix('>') {
        (true, r)
    } else if let Some(r) = s.strip_prefix('<') {
        (false, r)
    } else {
        (true, s)
    };
    let bytes = parse_byte_amount(rest)?;
    Some(if gt {
        SizeFilter::GreaterThan(bytes)
    } else {
        SizeFilter::LessThan(bytes)
    })
}

fn parse_byte_amount(s: &str) -> Option<u64> {
    let rest = s.trim();
    let (num_str, mult) = if let Some(r) = rest.strip_suffix("gb").or_else(|| rest.strip_suffix('g')) {
        (r, 1024u64 * 1024 * 1024)
    } else if let Some(r) = rest.strip_suffix("mb").or_else(|| rest.strip_suffix('m')) {
        (r, 1024u64 * 1024)
    } else if let Some(r) = rest.strip_suffix("kb").or_else(|| rest.strip_suffix('k')) {
        (r, 1024u64)
    } else {
        (rest.trim_end_matches('b'), 1u64)
    };
    let val: f64 = num_str.trim().parse().ok()?;
    Some((val * mult as f64) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rich_filters() {
        let q = parse_query("doc: 2026 ext:pdf;docx dm:7d size:>5mb !draft proj/合同");
        assert_eq!(q.branches.len(), 1);
        let b = &q.branches[0];
        assert_eq!(b.category, Some(FileCategory::Document));
        assert_eq!(b.path_terms, vec!["proj"]);
        assert_eq!(b.extensions, vec!["pdf", "docx"]);
        assert_eq!(b.exclude_terms, vec!["draft"]);
        assert_eq!(b.time_filter, Some(TimeFilter::WithinDays(7)));
        assert_eq!(b.size_filter, Some(SizeFilter::GreaterThan(5 * 1024 * 1024)));
    }

    #[test]
    fn parses_or_quotes_wildcard_regex_and_range() {
        let q = parse_query("\"工作 总结\" 2026*.pdf size:1mb..50mb | regex:^发票_\\d+\\.pdf$");
        assert_eq!(q.branches.len(), 2);
        assert!(matches!(q.branches[0].name_matchers[0], NameMatcher::ExactPhrase(_)));
        assert!(matches!(q.branches[0].name_matchers[1], NameMatcher::Wildcard { .. }));
        assert_eq!(
            q.branches[0].size_filter,
            Some(SizeFilter::Between(1024 * 1024, 50 * 1024 * 1024))
        );
        assert!(matches!(q.branches[1].name_matchers[0], NameMatcher::Regex { .. }));

        // Disabled mode treats everything literally
        let plain = parse_query_with_mode("ext:pdf | regex:^a", false);
        assert_eq!(plain.branches.len(), 1);
        assert_eq!(plain.branches[0].name_matchers.len(), 3);
        assert!(plain.branches[0].extensions.is_empty());
    }
}
