//! Standard-user portable indexer & real-time `ReadDirectoryChangesW` watcher.
//! Uses `FindFirstFileExW(FindExInfoBasic | FIND_FIRST_EX_LARGE_FETCH)` across
//! multiple threads so even without Administrator rights, FlashFind indexes fast
//! and immediately surfaces newly saved files.

use crate::filetime_to_unix_secs;
use crate::ntfs::quick_stat;
use flashfind_core::index::is_noise_dir_name;
use flashfind_core::{CompactIndex, NO_PARENT};
use parking_lot::RwLock;
use rayon::prelude::*;
use std::collections::HashMap;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FindClose, FindFirstFileExW, FindNextFileW, GetDriveTypeW,
    GetLogicalDriveStringsW, ReadDirectoryChangesW, FINDEX_INFO_LEVELS, FINDEX_SEARCH_OPS,
    FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_SYSTEM, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FIND_FIRST_EX_LARGE_FETCH, OPEN_EXISTING, WIN32_FIND_DATAW,
};

const DRIVE_FIXED: u32 = 3;

#[derive(Clone)]
struct ScannedNode {
    name: String,
    parent_local_idx: u32,
    is_dir: bool,
    hidden: bool,
    system: bool,
    is_noise: bool,
    modified_secs: u32,
    size: u64,
}

/// Phase 1 (<0.3s): Immediately indexes top 2 levels of every fixed drive (so `D:\123456` etc.
/// appear instantly!) PLUS the user's hottest folders (Desktop, Downloads, Documents, Pictures).
pub fn scan_hot_user_dirs(excluded: &[String], stop: &AtomicBool) -> Result<CompactIndex, String> {
    let mut index = CompactIndex::with_capacity(24_000);
    let excl_lower: Vec<String> = excluded.iter().map(|s| s.to_ascii_lowercase()).collect();

    // 1. Instant top-level & 2nd-level directories of ALL fixed drives (<40 ms)
    for drive in list_fixed_drives() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let root_str = format!("{drive}:");
        let vol = index.ensure_volume(&root_str);
        let root_path = PathBuf::from(format!("{drive}:\\"));
        for e in list_dir_win32(&root_path) {
            let is_heavy = e.is_dir && should_skip_heavy_dir(&e.name, &excl_lower);
            let idx = index.add_entry(
                vol,
                NO_PARENT,
                &e.name,
                e.is_dir,
                e.hidden,
                e.system,
                is_heavy || e.hidden || e.system,
                false,
                e.modified_secs,
                e.size,
            );
            if e.is_dir && !e.is_reparse && !is_heavy && !e.hidden && !e.system {
                let sub_path = root_path.join(&e.name);
                for child in list_dir_win32(&sub_path).into_iter().take(200) {
                    let c_heavy = child.is_dir && should_skip_heavy_dir(&child.name, &excl_lower);
                    index.add_entry(
                        vol,
                        idx,
                        &child.name,
                        child.is_dir,
                        child.hidden,
                        child.system,
                        c_heavy || child.hidden || child.system,
                        false,
                        child.modified_secs,
                        child.size,
                    );
                }
            }
        }
    }

    // 2. User profile hot folders
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let base = PathBuf::from(profile);
        for sub in ["Desktop", "Downloads", "Documents", "Pictures", "Videos", "Music"] {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let p = base.join(sub);
            if p.exists() {
                let root_str = p.to_string_lossy().into_owned();
                let (vol, root_parent_idx) = index.ensure_dir_chain(&root_str);
                let nodes = scan_tree(&p, &excl_lower, stop, 8);
                append_nodes(&mut index, vol, root_parent_idx, &nodes);
            }
        }
    }
    Ok(index)
}

/// Phase 2: Scans all local fixed drives in small parallel chunks (keeping peak scan RAM
/// ultra-low and anchoring all entries properly under drive-letter volumes `C:`, `D:`, `E:`).
pub fn scan_all_fixed_drives(excluded: &[String], stop: &AtomicBool) -> CompactIndex {
    let drives = list_fixed_drives();
    let excl_lower: Vec<String> = excluded.iter().map(|s| s.to_ascii_lowercase()).collect();

    let mut top_tasks: Vec<(u8, u32, PathBuf, bool)> = Vec::new();
    let mut index = CompactIndex::with_capacity(64_000);

    for drive in &drives {
        let root_str = format!("{drive}:");
        let vol = index.ensure_volume(&root_str);
        let root_path = PathBuf::from(format!("{drive}:\\"));
        let entries = list_dir_win32(&root_path);
        for e in entries {
            let is_heavy_sys = e.is_dir && should_skip_heavy_dir(&e.name, &excl_lower);
            let top_idx = index.add_entry(
                vol,
                NO_PARENT,
                &e.name,
                e.is_dir,
                e.hidden,
                e.system,
                is_heavy_sys || e.hidden || e.system,
                false,
                e.modified_secs,
                e.size,
            );
            if e.is_dir && !e.is_reparse && !is_heavy_sys {
                top_tasks.push((vol, top_idx, root_path.join(&e.name), e.hidden || e.system));
            }
        }
    }

    // Stream in small batches of 6 top-level directories so transient scan vectors are freed immediately
    for chunk in top_tasks.chunks(6) {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let batch: Vec<(u8, u32, Vec<ScannedNode>)> = chunk
            .par_iter()
            .filter_map(|(vol, parent_idx, path, parent_noise)| {
                if stop.load(Ordering::Relaxed) {
                    return None;
                }
                let mut nodes = scan_tree(path, &excl_lower, stop, 12);
                if *parent_noise {
                    for n in &mut nodes {
                        n.is_noise = true;
                    }
                }
                Some((*vol, *parent_idx, nodes))
            })
            .collect();

        for (vol, parent_idx, nodes) in batch {
            append_nodes(&mut index, vol, parent_idx, &nodes);
        }
    }

    index
}

fn append_nodes(index: &mut CompactIndex, vol: u8, root_parent_idx: u32, nodes: &[ScannedNode]) {
    let base = index.entries.len() as u32;
    for n in nodes {
        let parent_idx = if n.parent_local_idx == NO_PARENT {
            root_parent_idx
        } else {
            base + n.parent_local_idx
        };
        index.add_entry(
            vol,
            parent_idx,
            &n.name,
            n.is_dir,
            n.hidden,
            n.system,
            n.is_noise,
            false,
            n.modified_secs,
            n.size,
        );
    }
}

struct DirEntryRaw {
    name: String,
    is_dir: bool,
    hidden: bool,
    system: bool,
    is_reparse: bool,
    modified_secs: u32,
    size: u64,
}

fn list_dir_win32(dir: &Path) -> Vec<DirEntryRaw> {
    let mut out = Vec::new();
    let dir_s = dir.to_string_lossy();
    let pattern = if dir_s.ends_with('\\') {
        format!("{dir_s}*")
    } else {
        format!("{dir_s}\\*")
    };
    let pat_w: Vec<u16> = pattern.encode_utf16().chain(std::iter::once(0)).collect();
    let mut data = WIN32_FIND_DATAW::default();
    let h = unsafe {
        FindFirstFileExW(
            PCWSTR(pat_w.as_ptr()),
            FINDEX_INFO_LEVELS(1), // FindExInfoBasic
            &mut data as *mut _ as *mut _,
            FINDEX_SEARCH_OPS(0),
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    let Ok(handle) = h else {
        return out;
    };
    if handle == INVALID_HANDLE_VALUE {
        return out;
    }

    loop {
        let len = data
            .cFileName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(data.cFileName.len());
        let name = OsString::from_wide(&data.cFileName[..len])
            .to_string_lossy()
            .into_owned();
        if name != "." && name != ".." {
            let attrs = data.dwFileAttributes;
            out.push(DirEntryRaw {
                name,
                is_dir: (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0,
                hidden: (attrs & FILE_ATTRIBUTE_HIDDEN.0) != 0,
                system: (attrs & FILE_ATTRIBUTE_SYSTEM.0) != 0,
                is_reparse: (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0,
                modified_secs: filetime_to_unix_secs(
                    data.ftLastWriteTime.dwLowDateTime,
                    data.ftLastWriteTime.dwHighDateTime,
                ),
                size: ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64),
            });
        }
        if unsafe { FindNextFileW(handle, &mut data).is_err() } {
            break;
        }
    }
    unsafe {
        let _ = FindClose(handle);
    }
    out
}

fn scan_tree(
    root: &Path,
    excluded_lower: &[String],
    stop: &AtomicBool,
    max_depth: usize,
) -> Vec<ScannedNode> {
    let mut nodes: Vec<ScannedNode> = Vec::with_capacity(2048);
    let mut stack: Vec<(PathBuf, u32, usize, bool)> = vec![(root.to_path_buf(), NO_PARENT, 0, false)];

    while let Some((dir, parent_idx, depth, parent_noise)) = stack.pop() {
        if stop.load(Ordering::Relaxed) || depth > max_depth {
            continue;
        }
        let children = list_dir_win32(&dir);
        for c in children {
            let skip_recurse = c.is_dir && should_skip_heavy_dir(&c.name, excluded_lower);
            let node_noise = parent_noise || c.hidden || c.system || skip_recurse || (c.is_dir && is_noise_dir_name(&c.name));
            let my_idx = nodes.len() as u32;
            let name_clone = if c.is_dir && !c.is_reparse && !skip_recurse && depth < max_depth {
                Some(c.name.clone())
            } else {
                None
            };
            nodes.push(ScannedNode {
                name: c.name,
                parent_local_idx: parent_idx,
                is_dir: c.is_dir,
                hidden: c.hidden,
                system: c.system,
                is_noise: node_noise,
                modified_secs: c.modified_secs,
                size: c.size,
            });
            if let Some(sub) = name_clone {
                stack.push((dir.join(sub), my_idx, depth + 1, node_noise));
            }
        }
    }
    nodes
}

fn should_skip_heavy_dir(name: &str, excluded_lower: &[String]) -> bool {
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "$recycle.bin"
            | "system volume information"
            | "winsxs"
            | "node_modules"
            | ".git"
            | "__pycache__"
            | "windows"
            | "windows.old"
            | "$windows.~bt"
            | "appdata"
            | "programdata"
            | "recovery"
            | "perflogs"
            | "msocache"
            | "config.msi"
            | "target"
            | ".venv"
            | ".pnpm-store"
            | ".gradle"
            | ".cargo"
            | ".rustup"
            | ".npm"
            | ".m2"
            | ".cache"
            | "site-packages"
            | "mychromedevuserdata"
            | "db_storage"
            | "xwechat_files"
    ) {
        return true;
    }
    excluded_lower.iter().any(|e| e == &lower)
}

pub fn list_fixed_drives() -> Vec<char> {
    let mut out = Vec::new();
    let mut buf = [0u16; 256];
    let len = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) } as usize;
    if len == 0 {
        return out;
    }
    for part in buf[..len.min(buf.len())].split(|&c| c == 0) {
        if part.len() < 2 {
            continue;
        }
        let mut root_w = part.to_vec();
        root_w.push(0);
        if unsafe { GetDriveTypeW(PCWSTR(root_w.as_ptr())) } == DRIVE_FIXED {
            if let Some(ch) = char::from_u32(part[0] as u32) {
                out.push(ch.to_ascii_uppercase());
            }
        }
    }
    out
}

/// Real-time watcher using `ReadDirectoryChangesW` on user profile & fixed drives
/// so any newly saved/downloaded file immediately updates the index in portable mode.
pub fn watch_directories_forever(
    index: Arc<RwLock<CompactIndex>>,
    stop: Arc<AtomicBool>,
    on_update: Arc<RwLock<Option<Box<dyn Fn() + Send + Sync>>>>,
) {
    let mut watch_roots: Vec<PathBuf> = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let base = PathBuf::from(profile);
        for sub in ["Desktop", "Downloads", "Documents", "Pictures", "Videos"] {
            let p = base.join(sub);
            if p.exists() {
                watch_roots.push(p);
            }
        }
    }
    for d in list_fixed_drives() {
        if d != 'C' {
            watch_roots.push(PathBuf::from(format!("{d}:\\")));
        }
    }

    let mut handles = Vec::new();
    for root in watch_roots {
        let index = Arc::clone(&index);
        let stop = Arc::clone(&stop);
        let on_update = Arc::clone(&on_update);
        handles.push(std::thread::spawn(move || {
            watch_single_root(&root, index, stop, on_update);
        }));
    }
    for h in handles {
        let _ = h.join();
    }
}

fn watch_single_root(
    root: &Path,
    index: Arc<RwLock<CompactIndex>>,
    stop: Arc<AtomicBool>,
    on_update: Arc<RwLock<Option<Box<dyn Fn() + Send + Sync>>>>,
) {
    let root_w: Vec<u16> = root
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let dir_handle = unsafe {
        CreateFileW(
            PCWSTR(root_w.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    };
    let Ok(handle) = dir_handle else {
        return;
    };
    if handle == INVALID_HANDLE_VALUE {
        return;
    }

    let mut buf = vec![0u8; 64 * 1024];
    let mut path_cache: HashMap<String, u32> = HashMap::new();
    let mut dir_cache: HashMap<String, (u8, u32)> = HashMap::new();
    let mut last_rebuild = std::time::Instant::now();
    let mut pending_rebuild = false;
    let filter = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_LAST_WRITE
        | FILE_NOTIFY_CHANGE_SIZE;

    while !stop.load(Ordering::Relaxed) {
        let mut bytes_returned = 0u32;
        let ok = unsafe {
            ReadDirectoryChangesW(
                handle,
                buf.as_mut_ptr() as *mut _,
                buf.len() as u32,
                true,
                filter,
                Some(&mut bytes_returned),
                None,
                None,
            )
            .is_ok()
        };
        if !ok || bytes_returned == 0 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            continue;
        }

        // Collect clean user-file events OUTSIDE the index lock first so we never stall searches!
        enum PendingOp {
            Remove(String),
            Upsert {
                key_lower: String,
                parent_str: String,
                file_name: String,
                is_dir: bool,
                mtime: u32,
                size: u64,
            },
        }
        let mut ops: Vec<PendingOp> = Vec::new();
        let mut offset = 0usize;
        loop {
            if offset + std::mem::size_of::<FILE_NOTIFY_INFORMATION>() > bytes_returned as usize {
                break;
            }
            let info = unsafe { &*(buf.as_ptr().add(offset) as *const FILE_NOTIFY_INFORMATION) };
            let name_u16_len = (info.FileNameLength as usize) / 2;
            if offset + 12 + name_u16_len * 2 > bytes_returned as usize {
                break;
            }
            let name_slice =
                unsafe { std::slice::from_raw_parts(info.FileName.as_ptr(), name_u16_len) };
            let rel = OsString::from_wide(name_slice).to_string_lossy().into_owned();

            // Skip noisy app-database / cache churn BEFORE touching any lock or disk stat!
            if !is_noisy_watch_relpath(&rel) {
                let full_path = root.join(&rel);
                let full_str = full_path.to_string_lossy().into_owned();
                let key_lower = full_str.to_ascii_lowercase();

                match info.Action {
                    FILE_ACTION_REMOVED => {
                        ops.push(PendingOp::Remove(key_lower));
                    }
                    FILE_ACTION_ADDED | FILE_ACTION_MODIFIED | FILE_ACTION_RENAMED_NEW_NAME => {
                        if let Some(file_name) = full_path.file_name().and_then(|n| n.to_str()) {
                            if !flashfind_core::index::is_noise_name(file_name) {
                                if let Some(parent_str) = full_path.parent().and_then(|p| p.to_str()) {
                                    let (mtime, size) = quick_stat(&full_str)
                                        .unwrap_or((flashfind_core::FrecencyStore::now_secs(), 0));
                                    let is_dir = full_path.is_dir();
                                    ops.push(PendingOp::Upsert {
                                        key_lower,
                                        parent_str: parent_str.to_string(),
                                        file_name: file_name.to_string(),
                                        is_dir,
                                        mtime,
                                        size,
                                    });
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }

            if info.NextEntryOffset == 0 {
                break;
            }
            offset += info.NextEntryOffset as usize;
        }

        if !ops.is_empty() {
            let mut idx = index.write();
            for op in ops {
                match op {
                    PendingOp::Remove(key_lower) => {
                        if let Some(existing) = path_cache.remove(&key_lower) {
                            idx.mark_deleted(existing);
                            pending_rebuild = true;
                        }
                    }
                    PendingOp::Upsert {
                        key_lower,
                        parent_str,
                        file_name,
                        is_dir,
                        mtime,
                        size,
                    } => {
                        if let Some(&existing) = path_cache.get(&key_lower) {
                            idx.update_metadata(existing, mtime, size);
                        } else {
                            let parent_key = parent_str.to_ascii_lowercase();
                            let (vol, parent_idx) = if let Some(&cached) = dir_cache.get(&parent_key) {
                                cached
                            } else {
                                let pair = idx.ensure_dir_chain(&parent_str);
                                if dir_cache.len() < 4096 {
                                    dir_cache.insert(parent_key, pair);
                                }
                                pair
                            };
                            let new_id = idx.add_entry(
                                vol,
                                parent_idx,
                                &file_name,
                                is_dir,
                                false,
                                false,
                                false,
                                false,
                                mtime,
                                size,
                            );
                            if path_cache.len() < 8192 {
                                path_cache.insert(key_lower, new_id);
                            }
                        }
                        pending_rebuild = true;
                    }
                }
            }
            if pending_rebuild && last_rebuild.elapsed() >= std::time::Duration::from_millis(1500) {
                idx.rebuild_recent_cache();
                pending_rebuild = false;
                last_rebuild = std::time::Instant::now();
                drop(idx);
                if let Some(cb) = on_update.read().as_ref() {
                    cb();
                }
            }
        }
    }

    unsafe {
        let _ = CloseHandle(handle);
    }
}

fn is_noisy_watch_relpath(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    lower.contains("db_storage")
        || lower.contains("xwechat_files")
        || lower.contains("\\cache\\")
        || lower.contains("\\temp\\")
        || lower.contains("\\.git\\")
        || lower.contains("node_modules")
        || lower.contains("$recycle.bin")
        || lower.contains("appdata\\")
        || lower.ends_with(".tmp")
        || lower.ends_with(".log")
        || lower.ends_with(".db")
        || lower.ends_with(".db-wal")
        || lower.ends_with(".db-shm")
        || lower.ends_with(".db-journal")
        || lower.ends_with(".db-incremental")
        || lower.ends_with(".material")
}
