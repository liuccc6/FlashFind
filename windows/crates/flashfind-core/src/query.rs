//! Listary / Everything-style offline query parser.
//! Supports:
//! - Multi-term AND (`2026 发票`)
//! - Path segment filters (`docs/合同` or `d:\项目`)
//! - Extension filters (`ext:pdf;docx`, `*.mp4`)
//! - Category filters (`folder:` / `dir:`, `file:`, `doc:`, `img:`, `vid:`, `aud:`, `zip:`, `app:`, `code:`)
//! - Modified time filters (`dm:today`, `dm:yesterday`, `dm:7d`, `dm:30d`)
//! - Size filters (`size:>10mb`, `size:<500kb`)
//! - Exclusions (`!node_modules`, `!*.tmp`)

use crate::index::FileCategory;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeFilter {
    Today,
    Yesterday,
    WithinDays(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeFilter {
    GreaterThan(u64),
    LessThan(u64),
}

#[derive(Debug, Clone, Default)]
pub struct ParsedQuery {
    pub raw: String,
    /// Terms that must match the filename (or pinyin).
    pub name_terms: Vec<String>,
    /// Terms that must match anywhere in the full path (for `dir/file` or `d:\...`).
    pub path_terms: Vec<String>,
    /// Excluded substrings (from `!term`).
    pub exclude_terms: Vec<String>,
    /// Allowed extensions (lowercase without dot, e.g. `["pdf", "docx"]`).
    pub extensions: Vec<String>,
    /// Only directories (`folder:` / `dir:`).
    pub only_dirs: bool,
    /// Only files (`file:`).
    pub only_files: bool,
    /// Specific category filter (`doc:`, `img:`, etc.).
    pub category: Option<FileCategory>,
    /// Only apps (`app:`).
    pub only_apps: bool,
    /// Modified time filter (`dm:today`, `dm:7d`).
    pub time_filter: Option<TimeFilter>,
    /// File size filter (`size:>10m`).
    pub size_filter: Option<SizeFilter>,
}

impl ParsedQuery {
    pub fn is_empty(&self) -> bool {
        self.name_terms.is_empty()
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
}

pub fn parse_query(input: &str) -> ParsedQuery {
    let mut q = ParsedQuery {
        raw: input.trim().to_string(),
        ..Default::default()
    };

    for raw_tok in input.split_whitespace() {
        let tok = raw_tok.trim();
        if tok.is_empty() {
            continue;
        }
        let lower = tok.to_lowercase();

        // Exclusion `!something`
        if let Some(excl) = lower.strip_prefix('!') {
            if !excl.is_empty() {
                let cleaned = excl.trim_start_matches('*');
                if !cleaned.is_empty() {
                    q.exclude_terms.push(cleaned.to_string());
                }
            }
            continue;
        }

        // Prefix filters
        if let Some(rest) = lower.strip_prefix("ext:") {
            for ext in rest.split(|c| c == ';' || c == ',') {
                let e = ext.trim().trim_start_matches('.');
                if !e.is_empty() {
                    q.extensions.push(e.to_string());
                }
            }
            continue;
        }
        if let Some(rest) = lower.strip_prefix("dm:") {
            match rest {
                "today" | "1d" | "今天" => q.time_filter = Some(TimeFilter::Today),
                "yesterday" | "昨天" => q.time_filter = Some(TimeFilter::Yesterday),
                "week" | "7d" => q.time_filter = Some(TimeFilter::WithinDays(7)),
                "month" | "30d" => q.time_filter = Some(TimeFilter::WithinDays(30)),
                _ => {
                    if let Some(days) = rest.strip_suffix('d').and_then(|d| d.parse::<u32>().ok()) {
                        q.time_filter = Some(TimeFilter::WithinDays(days));
                    }
                }
            }
            continue;
        }
        if let Some(rest) = lower.strip_prefix("size:") {
            if let Some(sf) = parse_size_filter(rest) {
                q.size_filter = Some(sf);
            }
            continue;
        }

        // Category/type prefixes (can have suffix term, e.g. `doc:合同` or standalone `doc:`)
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
                    q.name_terms.push(rest.to_string());
                }
                continue;
            }
        }

        // Wildcard extension `*.pdf`
        if let Some(ext) = lower.strip_prefix("*.") {
            if !ext.is_empty() && !ext.contains('*') && !ext.contains('\\') && !ext.contains('/') {
                q.extensions.push(ext.to_string());
                continue;
            }
        }

        // Path-segmented term (`docs/合同` or `d:\proj`)
        if lower.contains('\\') || lower.contains('/') {
            let normalized = lower.replace('/', "\\");
            let parts: Vec<&str> = normalized.split('\\').filter(|p| !p.is_empty()).collect();
            if parts.len() >= 2 {
                // Earlier segments filter the path; last segment filters filename if not trailing slash
                let trailing_slash = normalized.ends_with('\\');
                if trailing_slash {
                    for p in parts {
                        q.path_terms.push(p.to_string());
                    }
                } else {
                    for &p in &parts[..parts.len() - 1] {
                        q.path_terms.push(p.to_string());
                    }
                    q.name_terms.push(parts[parts.len() - 1].to_string());
                }
            } else if let Some(single) = parts.first() {
                q.path_terms.push((*single).to_string());
            }
            continue;
        }

        q.name_terms.push(lower);
    }

    q
}

fn parse_size_filter(s: &str) -> Option<SizeFilter> {
    let (gt, rest) = if let Some(r) = s.strip_prefix('>') {
        (true, r)
    } else if let Some(r) = s.strip_prefix('<') {
        (false, r)
    } else {
        (true, s)
    };
    let rest = rest.trim();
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
    let bytes = (val * mult as f64) as u64;
    Some(if gt {
        SizeFilter::GreaterThan(bytes)
    } else {
        SizeFilter::LessThan(bytes)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rich_filters() {
        let q = parse_query("doc: 2026 ext:pdf;docx dm:7d size:>5mb !draft proj/合同");
        assert_eq!(q.category, Some(FileCategory::Document));
        assert_eq!(q.name_terms, vec!["2026", "合同"]);
        assert_eq!(q.path_terms, vec!["proj"]);
        assert_eq!(q.extensions, vec!["pdf", "docx"]);
        assert_eq!(q.exclude_terms, vec!["draft"]);
        assert_eq!(q.time_filter, Some(TimeFilter::WithinDays(7)));
        assert_eq!(q.size_filter, Some(SizeFilter::GreaterThan(5 * 1024 * 1024)));
    }
}
