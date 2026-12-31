//! Local habit-learning (Frecency) store — learns which files, folders, and apps
//! the user opens most frequently & recently, persisted locally without network.

use parking_lot::RwLock;
use std::collections::HashMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy)]
struct UsageRecord {
    count: u32,
    last_used_secs: u32,
}

#[derive(Debug, Default)]
pub struct FrecencyStore {
    records: RwLock<HashMap<String, UsageRecord>>,
    recent_folders: RwLock<Vec<String>>,
}

impl FrecencyStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn now_secs() -> u32 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs().min(u32::MAX as u64) as u32)
            .unwrap_or(0)
    }

    pub fn record_open(&self, path: &str, is_dir: bool) {
        let now = Self::now_secs();
        let key = path.to_ascii_lowercase();
        {
            let mut map = self.records.write();
            let rec = map.entry(key).or_insert(UsageRecord {
                count: 0,
                last_used_secs: now,
            });
            rec.count = rec.count.saturating_add(1);
            rec.last_used_secs = now;
        }
        let folder = if is_dir {
            Some(path.to_string())
        } else {
            Path::new(path).parent().map(|p| p.to_string_lossy().into_owned())
        };
        if let Some(dir) = folder {
            let mut rf = self.recent_folders.write();
            rf.retain(|existing| !existing.eq_ignore_ascii_case(&dir));
            rf.insert(0, dir);
            if rf.len() > 30 {
                rf.truncate(30);
            }
        }
    }

    /// Returns a score boost (0..220) combining launch count and exponential time decay.
    pub fn score_boost(&self, path: &str, now_secs: u32) -> i32 {
        let key = path.to_ascii_lowercase();
        let map = self.records.read();
        let Some(rec) = map.get(&key) else {
            return 0;
        };
        let age_hours = now_secs.saturating_sub(rec.last_used_secs) as f64 / 3600.0;
        let decay = if age_hours < 4.0 {
            1.5
        } else if age_hours < 24.0 {
            1.2
        } else if age_hours < 24.0 * 7.0 {
            0.9
        } else if age_hours < 24.0 * 30.0 {
            0.6
        } else {
            0.35
        };
        let base = (rec.count as f64).ln_1p() * 55.0 * decay;
        (base as i32).clamp(0, 220)
    }

    pub fn recent_folders(&self) -> Vec<String> {
        self.recent_folders.read().clone()
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = String::new();
        {
            let map = self.records.read();
            for (k, v) in map.iter() {
                out.push_str(&format!("U\t{}\t{}\t{}\n", v.count, v.last_used_secs, k));
            }
        }
        {
            let rf = self.recent_folders.read();
            for dir in rf.iter() {
                out.push_str(&format!("D\t{}\n", dir));
            }
        }
        std::fs::write(path, out)
    }

    pub fn load_from(path: &Path) -> Self {
        let store = Self::new();
        let Ok(content) = std::fs::read_to_string(path) else {
            return store;
        };
        let mut map = store.records.write();
        let mut rf = store.recent_folders.write();
        for line in content.lines() {
            if let Some(rest) = line.strip_prefix("U\t") {
                let mut parts = rest.splitn(3, '\t');
                if let (Some(c), Some(t), Some(k)) = (parts.next(), parts.next(), parts.next()) {
                    if let (Ok(count), Ok(last_used_secs)) = (c.parse(), t.parse()) {
                        map.insert(k.to_string(), UsageRecord { count, last_used_secs });
                    }
                }
            } else if let Some(dir) = line.strip_prefix("D\t") {
                if !dir.is_empty() && rf.len() < 30 {
                    rf.push(dir.to_string());
                }
            }
        }
        drop(map);
        drop(rf);
        store
    }
}
