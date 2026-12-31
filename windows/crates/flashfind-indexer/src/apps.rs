//! Start Menu application & shortcut indexer so FlashFind launches local apps
//! instantly (just like Listary) by name or Chinese Pinyin.

use flashfind_core::CompactIndex;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub fn index_start_menu_apps(index: &mut CompactIndex) {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(pd) = std::env::var("ProgramData") {
        roots.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        roots.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }

    let mut seen_names: HashSet<String> = HashSet::new();
    for root in roots {
        if !root.exists() {
            continue;
        }
        walk_app_dir(index, &root, &mut seen_names);
    }
}

fn walk_app_dir(index: &mut CompactIndex, dir: &Path, seen: &mut HashSet<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_app_dir(index, &path, seen);
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "lnk" | "exe" | "appref-ms") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower_stem = stem.to_ascii_lowercase();
        // Skip uninstallers and help links
        if lower_stem.contains("uninstall")
            || lower_stem.contains("卸载")
            || lower_stem.contains("readme")
            || lower_stem.contains("help")
            || lower_stem.contains("website")
        {
            continue;
        }
        if !seen.insert(lower_stem) {
            continue;
        }

        let modified = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs().min(u32::MAX as u64) as u32)
            .unwrap_or(0);

        // Store under its true parent directory chain anchored at drive letter (e.g. `C:`)
        if let Some(parent_str) = path.parent().and_then(|p| p.to_str()) {
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(stem);
            let (vol, parent_idx) = index.ensure_dir_chain(parent_str);
            index.add_entry(
                vol,
                parent_idx,
                file_name,
                false,
                false,
                false,
                false,
                true, // FLAG_IS_APP_ITEM
                modified,
                0,
            );
        }
    }
}
