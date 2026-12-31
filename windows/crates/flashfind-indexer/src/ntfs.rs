//! High-speed NTFS MFT/USN Journal indexer and real-time watcher.
//! Uses official Win32 `FSCTL_QUERY_USN_JOURNAL`, `FSCTL_ENUM_USN_DATA`, and
//! `FSCTL_READ_USN_JOURNAL` APIs for safe, ultra-fast indexing across NTFS volumes.

use crate::filetime_to_unix_secs;
use flashfind_core::{CompactIndex, EntryFlags, NO_PARENT};
use parking_lot::RwLock;
use rayon::prelude::*;
use std::collections::HashMap;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FindClose, FindFirstFileExW, FindNextFileW, GetDriveTypeW,
    GetFileAttributesExW, GetLogicalDriveStringsW, GetVolumeInformationW,
    FINDEX_INFO_LEVELS, FINDEX_SEARCH_OPS, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
    FILE_ATTRIBUTE_SYSTEM, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FIND_FIRST_EX_LARGE_FETCH, GET_FILEEX_INFO_LEVELS, OPEN_EXISTING,
    WIN32_FILE_ATTRIBUTE_DATA, WIN32_FIND_DATAW,
};
use windows::Win32::System::Ioctl::{
    FSCTL_ENUM_USN_DATA, FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL, MFT_ENUM_DATA_V0,
    READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0, USN_RECORD_V2,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const DRIVE_FIXED: u32 = 3;
const GENERIC_READ_FLAG: u32 = 0x8000_0000;

const USN_REASON_DATA_OVERWRITE: u32 = 0x0000_0001;
const USN_REASON_DATA_EXTEND: u32 = 0x0000_0002;
const USN_REASON_FILE_CREATE: u32 = 0x0000_0100;
const USN_REASON_FILE_DELETE: u32 = 0x0000_0200;
const USN_REASON_RENAME_NEW_NAME: u32 = 0x0000_2000;
const USN_REASON_BASIC_INFO_CHANGE: u32 = 0x0000_8000;
const USN_REASON_CLOSE: u32 = 0x8000_0000;

pub struct VolumeUsnTracker {
    pub drive_letter: char,
    pub volume_idx: u8,
    pub journal_id: u64,
    pub next_usn: i64,
    pub frn_to_idx: HashMap<u64, u32>,
}

/// Returns true if the current process is running with Administrator elevation.
pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elev.TokenIsElevated != 0
    }
}

/// Lists all local fixed NTFS drive letters (e.g. `['C', 'D', 'E']`).
pub fn list_fixed_ntfs_drives() -> Vec<char> {
    let mut out = Vec::new();
    let mut buf = [0u16; 256];
    let len = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) } as usize;
    if len == 0 {
        return out;
    }
    let slice = &buf[..len.min(buf.len())];
    for part in slice.split(|&c| c == 0) {
        if part.len() < 2 {
            continue;
        }
        let mut root_w = part.to_vec();
        root_w.push(0);
        let dtype = unsafe { GetDriveTypeW(PCWSTR(root_w.as_ptr())) };
        if dtype != DRIVE_FIXED {
            continue;
        }
        let mut fs_name = [0u16; 32];
        let ok = unsafe {
            GetVolumeInformationW(
                PCWSTR(root_w.as_ptr()),
                None,
                None,
                None,
                None,
                Some(&mut fs_name),
            )
            .is_ok()
        };
        if ok {
            let fs_len = fs_name.iter().position(|&c| c == 0).unwrap_or(fs_name.len());
            let fs = String::from_utf16_lossy(&fs_name[..fs_len]);
            if fs.eq_ignore_ascii_case("NTFS") {
                if let Some(ch) = char::from_u32(part[0] as u32) {
                    out.push(ch.to_ascii_uppercase());
                }
            }
        }
    }
    out
}

fn open_volume_handle(drive: char) -> Result<HANDLE, String> {
    let path: Vec<u16> = format!(r"\\.\{}:", drive)
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            GENERIC_READ_FLAG,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }
    .map_err(|e| format!("CreateFileW({drive}:): {e}"))?;
    if handle == INVALID_HANDLE_VALUE {
        return Err(format!("invalid volume handle for {drive}:"));
    }
    Ok(handle)
}

struct RawUsnItem {
    frn: u64,
    parent_frn: u64,
    attrs: u32,
    name: String,
}

/// Scans all local fixed NTFS drives using `FSCTL_ENUM_USN_DATA`, builds the 20-byte
/// `CompactIndex`, and hydrates modified timestamps & file sizes on non-noise directories
/// in parallel so recent files are instantly accurate.
pub fn scan_all_ntfs_volumes(
    excluded: &[String],
    stop: &AtomicBool,
) -> Result<(CompactIndex, Vec<VolumeUsnTracker>), String> {
    let drives = list_fixed_ntfs_drives();
    if drives.is_empty() {
        return Err("No NTFS fixed drives found".into());
    }

    let mut index = CompactIndex::with_capacity(300_000);
    let mut trackers = Vec::new();

    for drive in drives {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let handle = match open_volume_handle(drive) {
            Ok(h) => h,
            Err(_) => continue,
        };

        let mut journal = USN_JOURNAL_DATA_V0::default();
        let mut bytes_ret = 0u32;
        let q_ok = unsafe {
            DeviceIoControl(
                handle,
                FSCTL_QUERY_USN_JOURNAL,
                None,
                0,
                Some(&mut journal as *mut _ as *mut _),
                std::mem::size_of::<USN_JOURNAL_DATA_V0>() as u32,
                Some(&mut bytes_ret),
                None,
            )
            .is_ok()
        };
        if !q_ok {
            unsafe {
                let _ = CloseHandle(handle);
            }
            continue;
        }

        let mut raw_items: Vec<RawUsnItem> = Vec::with_capacity(120_000);
        let mut enum_data = MFT_ENUM_DATA_V0 {
            StartFileReferenceNumber: 0,
            LowUsn: 0,
            HighUsn: journal.NextUsn,
        };
        let mut buf = vec![0u8; 1024 * 1024]; // 1 MB sequential transfer buffer

        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let mut returned = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    handle,
                    FSCTL_ENUM_USN_DATA,
                    Some(&enum_data as *const _ as *const _),
                    std::mem::size_of::<MFT_ENUM_DATA_V0>() as u32,
                    Some(buf.as_mut_ptr() as *mut _),
                    buf.len() as u32,
                    Some(&mut returned),
                    None,
                )
                .is_ok()
            };
            if !ok || returned <= 8 {
                break;
            }
            let next_start = u64::from_le_bytes(buf[0..8].try_into().unwrap());
            enum_data.StartFileReferenceNumber = next_start;

            let mut offset = 8usize;
            let limit = returned as usize;
            while offset + std::mem::size_of::<USN_RECORD_V2>() <= limit {
                let rec = unsafe { &*(buf.as_ptr().add(offset) as *const USN_RECORD_V2) };
                if rec.RecordLength == 0 || offset + rec.RecordLength as usize > limit {
                    break;
                }
                if rec.MajorVersion == 2 && rec.FileNameLength > 0 {
                    let name_start = offset + rec.FileNameOffset as usize;
                    let name_bytes = rec.FileNameLength as usize;
                    if name_start + name_bytes <= limit {
                        let u16_count = name_bytes / 2;
                        let mut utf16 = Vec::with_capacity(u16_count);
                        for k in 0..u16_count {
                            let lo = buf[name_start + k * 2];
                            let hi = buf[name_start + k * 2 + 1];
                            utf16.push(u16::from_le_bytes([lo, hi]));
                        }
                        let name = OsString::from_wide(&utf16).to_string_lossy().into_owned();
                        raw_items.push(RawUsnItem {
                            frn: rec.FileReferenceNumber & 0x0000_FFFF_FFFF_FFFF,
                            parent_frn: rec.ParentFileReferenceNumber & 0x0000_FFFF_FFFF_FFFF,
                            attrs: rec.FileAttributes,
                            name,
                        });
                    }
                }
                offset += rec.RecordLength as usize;
            }
        }

        unsafe {
            let _ = CloseHandle(handle);
        }

        if raw_items.is_empty() {
            continue;
        }

        let vol_root = format!("{drive}:");
        let vol_idx = index.ensure_volume(&vol_root);
        let mut frn_to_idx: HashMap<u64, u32> = HashMap::with_capacity(raw_items.len());

        // First pass: insert all entries with NO_PARENT temporarily
        let start_idx = index.entries.len();
        for item in &raw_items {
            let is_dir = (item.attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
            let hidden = (item.attrs & FILE_ATTRIBUTE_HIDDEN.0) != 0;
            let system = (item.attrs & FILE_ATTRIBUTE_SYSTEM.0) != 0;
            let idx = index.add_entry(
                vol_idx,
                NO_PARENT,
                &item.name,
                is_dir,
                hidden,
                system,
                false,
                false,
                0,
                0,
            );
            frn_to_idx.insert(item.frn, idx);
        }

        // Second pass: resolve parent indices via FRN map
        for (i, item) in raw_items.iter().enumerate() {
            let idx = start_idx + i;
            if let Some(&p_idx) = frn_to_idx.get(&item.parent_frn) {
                if p_idx != idx as u32 {
                    index.entries[idx].parent_idx = p_idx;
                }
            }
        }

        trackers.push(VolumeUsnTracker {
            drive_letter: drive,
            volume_idx: vol_idx,
            journal_id: journal.UsnJournalID,
            next_usn: journal.NextUsn,
            frn_to_idx,
        });
    }

    if index.entries.is_empty() {
        return Err("NTFS USN enumeration returned no items".into());
    }

    // Mark noise directories BEFORE hydrating timestamps so we skip Windows\WinSxS/node_modules!
    index.propagate_noise_flags(excluded);

    // Parallel fast metadata hydration (modified_secs & size) for non-noise directories
    hydrate_clean_directory_metadata(&mut index, stop);

    Ok((index, trackers))
}

/// Uses fast `FindFirstFileExW(FindExInfoBasic | FIND_FIRST_EX_LARGE_FETCH)` across clean
/// directories in parallel to populate exact `modified_secs` & `size` for all user files.
fn hydrate_clean_directory_metadata(index: &mut CompactIndex, stop: &AtomicBool) {
    // Collect unique clean directories and map (dir_idx -> child name -> entry_idx)
    let mut dir_children: HashMap<u32, Vec<(String, u32)>> = HashMap::new();
    let mut root_vols: HashMap<u8, Vec<(String, u32)>> = HashMap::new();

    for (i, e) in index.entries.iter().enumerate() {
        if e.is_deleted() || e.is_noise() || e.is_hidden_or_system() {
            continue;
        }
        let name = index.entry_name_unchecked(e).to_ascii_lowercase();
        if e.parent_idx == NO_PARENT {
            root_vols.entry(e.volume_idx()).or_default().push((name, i as u32));
        } else {
            dir_children.entry(e.parent_idx).or_default().push((name, i as u32));
        }
    }

    // Build work list: (dir_path, children_lookup)
    let mut work: Vec<(String, Vec<(String, u32)>)> = Vec::with_capacity(dir_children.len() + root_vols.len());
    for (vol_idx, children) in root_vols {
        if let Some(root) = index.volumes.get(vol_idx as usize) {
            work.push((format!("{root}\\"), children));
        }
    }
    for (dir_idx, children) in dir_children {
        let p = index.resolve_path(dir_idx);
        if !p.is_empty() {
            work.push((p, children));
        }
    }

    // Parallel stat via FindFirstFileExW per directory (1 syscall batch per folder!)
    let updates: Vec<(u32, u32, u64)> = work
        .into_par_iter()
        .flat_map_iter(|(dir_path, children)| {
            if stop.load(Ordering::Relaxed) {
                return Vec::new();
            }
            let mut map: HashMap<String, u32> = HashMap::with_capacity(children.len());
            for (k, v) in children {
                map.insert(k, v);
            }
            let mut out = Vec::with_capacity(map.len());
            let pattern = if dir_path.ends_with('\\') {
                format!("{dir_path}*")
            } else {
                format!("{dir_path}\\*")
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
            if handle != INVALID_HANDLE_VALUE {
                loop {
                    let len = data
                        .cFileName
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(data.cFileName.len());
                    let name = OsString::from_wide(&data.cFileName[..len])
                        .to_string_lossy()
                        .to_ascii_lowercase();
                    if let Some(&idx) = map.get(&name) {
                        let mtime = filetime_to_unix_secs(
                            data.ftLastWriteTime.dwLowDateTime,
                            data.ftLastWriteTime.dwHighDateTime,
                        );
                        let size = ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64);
                        out.push((idx, mtime, size));
                    }
                    if unsafe { FindNextFileW(handle, &mut data).is_err() } {
                        break;
                    }
                }
                unsafe {
                    let _ = FindClose(handle);
                }
            }
            out
        })
        .collect();

    for (idx, mtime, size) in updates {
        index.update_metadata(idx, mtime, size);
    }
}

/// Continuously tails NTFS USN Journal for all tracked volumes, updating `CompactIndex`
/// within milliseconds whenever any file is created, modified, renamed, or deleted.
pub fn watch_usn_forever(
    trackers: Vec<VolumeUsnTracker>,
    index: Arc<RwLock<CompactIndex>>,
    stop: Arc<AtomicBool>,
    on_update: Arc<RwLock<Option<Box<dyn Fn() + Send + Sync>>>>,
) {
    let mut handles = Vec::new();
    for mut tracker in trackers {
        let index = Arc::clone(&index);
        let stop = Arc::clone(&stop);
        let on_update = Arc::clone(&on_update);
        let th = std::thread::spawn(move || {
            let Ok(vol_handle) = open_volume_handle(tracker.drive_letter) else {
                return;
            };
            let mut buf = vec![0u8; 64 * 1024];
            let mask = USN_REASON_FILE_CREATE
                | USN_REASON_FILE_DELETE
                | USN_REASON_RENAME_NEW_NAME
                | USN_REASON_DATA_OVERWRITE
                | USN_REASON_DATA_EXTEND
                | USN_REASON_BASIC_INFO_CHANGE
                | USN_REASON_CLOSE;

            while !stop.load(Ordering::Relaxed) {
                let read_data = READ_USN_JOURNAL_DATA_V0 {
                    StartUsn: tracker.next_usn,
                    ReasonMask: mask,
                    ReturnOnlyOnClose: 0,
                    Timeout: 0,
                    BytesToWaitFor: 0,
                    UsnJournalID: tracker.journal_id,
                };
                let mut returned = 0u32;
                let ok = unsafe {
                    DeviceIoControl(
                        vol_handle,
                        FSCTL_READ_USN_JOURNAL,
                        Some(&read_data as *const _ as *const _),
                        std::mem::size_of::<READ_USN_JOURNAL_DATA_V0>() as u32,
                        Some(buf.as_mut_ptr() as *mut _),
                        buf.len() as u32,
                        Some(&mut returned),
                        None,
                    )
                    .is_ok()
                };

                if !ok || returned <= 8 {
                    std::thread::sleep(std::time::Duration::from_millis(600));
                    continue;
                }

                tracker.next_usn = i64::from_le_bytes(buf[0..8].try_into().unwrap());
                let limit = returned as usize;
                let mut offset = 8usize;
                let mut changed = false;

                while offset + std::mem::size_of::<USN_RECORD_V2>() <= limit {
                    let rec = unsafe { &*(buf.as_ptr().add(offset) as *const USN_RECORD_V2) };
                    if rec.RecordLength == 0 || offset + rec.RecordLength as usize > limit {
                        break;
                    }
                    if rec.MajorVersion == 2 && rec.FileNameLength > 0 {
                        let name_start = offset + rec.FileNameOffset as usize;
                        let name_bytes = rec.FileNameLength as usize;
                        if name_start + name_bytes <= limit {
                            let u16_count = name_bytes / 2;
                            let mut utf16 = Vec::with_capacity(u16_count);
                            for k in 0..u16_count {
                                utf16.push(u16::from_le_bytes([
                                    buf[name_start + k * 2],
                                    buf[name_start + k * 2 + 1],
                                ]));
                            }
                            let name = OsString::from_wide(&utf16).to_string_lossy().into_owned();
                            let frn = rec.FileReferenceNumber & 0x0000_FFFF_FFFF_FFFF;
                            let parent_frn = rec.ParentFileReferenceNumber & 0x0000_FFFF_FFFF_FFFF;
                            let reason = rec.Reason;
                            let is_dir = (rec.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                            let hidden = (rec.FileAttributes & FILE_ATTRIBUTE_HIDDEN.0) != 0;
                            let system = (rec.FileAttributes & FILE_ATTRIBUTE_SYSTEM.0) != 0;

                            let mut idx = index.write();
                            if (reason & USN_REASON_FILE_DELETE) != 0 {
                                if let Some(existing) = tracker.frn_to_idx.remove(&frn) {
                                    idx.mark_deleted(existing);
                                    changed = true;
                                }
                            } else {
                                let parent_idx = tracker
                                    .frn_to_idx
                                    .get(&parent_frn)
                                    .copied()
                                    .unwrap_or(NO_PARENT);
                                let parent_noise = parent_idx != NO_PARENT
                                    && idx
                                        .entries
                                        .get(parent_idx as usize)
                                        .map(|e| e.is_noise())
                                        .unwrap_or(false);

                                if let Some(&existing) = tracker.frn_to_idx.get(&frn) {
                                    let now_s = flashfind_core::FrecencyStore::now_secs();
                                    if (reason & USN_REASON_RENAME_NEW_NAME) != 0 {
                                        idx.rename_entry(existing, parent_idx, &name, now_s);
                                    }
                                    let full = idx.resolve_path(existing);
                                    if let Some((mt, sz)) = quick_stat(&full) {
                                        idx.update_metadata(existing, mt, sz);
                                    } else {
                                        let prev_sz = idx.entry_size(existing);
                                        idx.update_metadata(existing, now_s, prev_sz);
                                    }
                                    changed = true;
                                } else {
                                    let now_s = flashfind_core::FrecencyStore::now_secs();
                                    let new_idx = idx.add_entry(
                                        tracker.volume_idx,
                                        parent_idx,
                                        &name,
                                        is_dir,
                                        hidden,
                                        system,
                                        parent_noise,
                                        false,
                                        now_s,
                                        0,
                                    );
                                    if parent_noise {
                                        idx.entries[new_idx as usize].flags |= EntryFlags::IS_NOISE;
                                    }
                                    let full = idx.resolve_path(new_idx);
                                    if let Some((mt, sz)) = quick_stat(&full) {
                                        idx.update_metadata(new_idx, mt, sz);
                                    }
                                    tracker.frn_to_idx.insert(frn, new_idx);
                                    changed = true;
                                }
                            }
                        }
                    }
                    offset += rec.RecordLength as usize;
                }

                if changed {
                    index.write().rebuild_recent_cache();
                    if let Some(cb) = on_update.read().as_ref() {
                        cb();
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(1200));
            }
            unsafe {
                let _ = CloseHandle(vol_handle);
            }
        });
        handles.push(th);
    }

    for h in handles {
        let _ = h.join();
    }
}

pub fn quick_stat(path: &str) -> Option<(u32, u64)> {
    let wide: Vec<u16> = std::ffi::OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut info = WIN32_FILE_ATTRIBUTE_DATA::default();
    let ok = unsafe {
        GetFileAttributesExW(
            PCWSTR(wide.as_ptr()),
            GET_FILEEX_INFO_LEVELS(0), // GetFileExInfoStandard
            &mut info as *mut _ as *mut _,
        )
        .is_ok()
    };
    if !ok {
        return None;
    }
    let mt = filetime_to_unix_secs(
        info.ftLastWriteTime.dwLowDateTime,
        info.ftLastWriteTime.dwHighDateTime,
    );
    let sz = ((info.nFileSizeHigh as u64) << 32) | (info.nFileSizeLow as u64);
    Some((mt, sz))
}
