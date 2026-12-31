//! Pure-offline persistent search history with prefix & substring autocomplete.
//! Example: if the user previously searched `123456`, typing `123` immediately
//! suggests `123456` so clicking or pressing Enter/Tab fills and searches it.

use parking_lot::RwLock;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub query: String,
    pub count: u32,
    pub last_used_secs: u32,
}

#[derive(Debug, Default)]
pub struct SearchHistory {
    entries: RwLock<Vec<HistoryEntry>>,
}

impl SearchHistory {
    pub fn new() -> Self {
        Self::default()
    }

    fn now_secs() -> u32 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs().min(u32::MAX as u64) as u32)
            .unwrap_or(0)
    }

    /// Records a search query (ignores empty or single-character noise).
    pub fn record(&self, raw_query: &str) {
        let q = raw_query.trim();
        if q.chars().count() < 2 || q.len() > 120 {
            return;
        }
        let now = Self::now_secs();
        let mut list = self.entries.write();
        if let Some(pos) = list.iter().position(|e| e.query.eq_ignore_ascii_case(q)) {
            let mut item = list.remove(pos);
            item.query = q.to_string();
            item.count = item.count.saturating_add(1);
            item.last_used_secs = now;
            list.insert(0, item);
        } else {
            list.insert(
                0,
                HistoryEntry {
                    query: q.to_string(),
                    count: 1,
                    last_used_secs: now,
                },
            );
            if list.len() > 300 {
                list.truncate(300);
            }
        }
    }

    /// Returns up to `limit` matching search history suggestions for `input`.
    /// - When `input` is empty: returns most recent searches.
    /// - When `input` is non-empty (e.g. `123`): prioritizes prefix matches (`123456`)
    ///   strictly different from `input`, then substring matches, ordered by recency + frequency.
    pub fn suggest(&self, input: &str, limit: usize) -> Vec<String> {
        let trimmed = input.trim();
        let lower = trimmed.to_lowercase();
        let list = self.entries.read();

        if lower.is_empty() {
            return list.iter().take(limit).map(|e| e.query.clone()).collect();
        }

        let mut scored: Vec<(i32, u32, &str)> = Vec::new();
        for e in list.iter() {
            let el = e.query.to_lowercase();
            if el == lower {
                continue; // already typed exact query
            }
            let base = if el.starts_with(&lower) {
                1000
            } else if el.contains(&lower) {
                500
            } else {
                continue;
            };
            let bonus = (e.count.min(50) as i32) * 8;
            scored.push((base + bonus, e.last_used_secs, e.query.as_str()));
        }

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        scored
            .into_iter()
            .take(limit)
            .map(|(_, _, q)| q.to_string())
            .collect()
    }

    pub fn remove(&self, query: &str) {
        let mut list = self.entries.write();
        list.retain(|e| !e.query.eq_ignore_ascii_case(query));
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let list = self.entries.read();
        let mut out = String::new();
        for e in list.iter() {
            let clean = e.query.replace(['\t', '\r', '\n'], " ");
            out.push_str(&format!("{}\t{}\t{}\n", e.count, e.last_used_secs, clean));
        }
        std::fs::write(path, out)
    }

    pub fn load_from(path: &Path) -> Self {
        let store = Self::new();
        let Ok(text) = std::fs::read_to_string(path) else {
            return store;
        };
        let mut list = store.entries.write();
        for line in text.lines() {
            let mut parts = line.splitn(3, '\t');
            if let (Some(c), Some(ts), Some(q)) = (parts.next(), parts.next(), parts.next()) {
                if let (Ok(count), Ok(last_used_secs)) = (c.parse(), ts.parse()) {
                    let q = q.trim();
                    if !q.is_empty() && list.len() < 300 {
                        list.push(HistoryEntry {
                            query: q.to_string(),
                            count,
                            last_used_secs,
                        });
                    }
                }
            }
        }
        drop(list);
        store
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_prefix_history_cleanly() {
        let hist = SearchHistory::new();
        hist.record("123456");
        hist.record("2026电子发票");
        hist.record("abc123def");

        let s = hist.suggest("123", 5);
        assert_eq!(s[0], "123456");
        assert_eq!(s[1], "abc123def");

        // Exact typed query shouldn't repeat itself
        assert!(hist.suggest("123456", 5).is_empty());

        let tmp = std::env::temp_dir().join("flashfind_hist_test.tsv");
        hist.save_to(&tmp).unwrap();
        let loaded = SearchHistory::load_from(&tmp);
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(loaded.suggest("123", 3)[0], "123456");
    }
}
