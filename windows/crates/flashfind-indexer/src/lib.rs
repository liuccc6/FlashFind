pub mod apps;
pub mod fallback;
pub mod ntfs;
pub mod service;

use flashfind_core::{load_snapshot, save_snapshot, AppConfig, CompactIndex, IndexStats};
use parking_lot::RwLock;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexBackendMode {
    Loading,
    ServicePipe,
    DirectNtfs,
    PortableFallback,
}

#[derive(Debug, Clone)]
pub struct IndexStatus {
    pub mode: IndexBackendMode,
    pub is_scanning: bool,
    pub message: String,
    pub stats: IndexStats,
    pub last_scan_ms: u64,
}

pub struct IndexEngine {
    pub index: Arc<RwLock<CompactIndex>>,
    status: Arc<RwLock<IndexStatus>>,
    stop_flag: Arc<AtomicBool>,
    snapshot_path: PathBuf,
    excluded_dirs: Vec<String>,
    on_update: Arc<RwLock<Option<Box<dyn Fn() + Send + Sync>>>>,
}

impl IndexEngine {
    pub fn new(config: &AppConfig) -> Self {
        let snapshot_path = AppConfig::default_data_dir().join("index.ffdb");
        let mut initial_index = CompactIndex::with_capacity(64_000);
        let mut loaded_from_cache = false;

        if let Ok(mut cached) = load_snapshot(&snapshot_path) {
            if !cached.entries.is_empty() {
                cached.propagate_noise_flags(&config.excluded_dirs);
                cached.rebuild_recent_cache();
                initial_index = cached;
                loaded_from_cache = true;
            }
        }

        let stats = initial_index.stats();
        let status = IndexStatus {
            mode: IndexBackendMode::Loading,
            is_scanning: true,
            message: if loaded_from_cache {
                format!("已秒加载缓存 ({} 项)，正在同步最新变动…", stats.active_entries)
            } else {
                "正在高速建立本地文件索引…".to_string()
            },
            stats,
            last_scan_ms: 0,
        };

        Self {
            index: Arc::new(RwLock::new(initial_index)),
            status: Arc::new(RwLock::new(status)),
            stop_flag: Arc::new(AtomicBool::new(false)),
            snapshot_path,
            excluded_dirs: config.excluded_dirs.clone(),
            on_update: Arc::new(RwLock::new(None)),
        }
    }

    pub fn set_on_update<F: Fn() + Send + Sync + 'static>(&self, cb: F) {
        *self.on_update.write() = Some(Box::new(cb));
    }

    pub fn status(&self) -> IndexStatus {
        let mut st = self.status.read().clone();
        st.stats = self.index.read().stats();
        st
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        let idx = self.index.read();
        if !idx.entries.is_empty() {
            let _ = save_snapshot(&idx, &self.snapshot_path);
        }
    }

    /// Starts background indexing + real-time file monitoring automatically selecting
    /// the best available mode: Local Service Pipe -> Direct NTFS MFT/USN -> Portable Fallback.
    pub fn start_background(&self) {
        let index = Arc::clone(&self.index);
        let status = Arc::clone(&self.status);
        let stop = Arc::clone(&self.stop_flag);
        let snapshot_path = self.snapshot_path.clone();
        let excluded = self.excluded_dirs.clone();
        let on_update = Arc::clone(&self.on_update);

        std::thread::Builder::new()
            .name("flashfind-indexer".into())
            .spawn(move || {
                let notify = || {
                    if let Some(cb) = on_update.read().as_ref() {
                        cb();
                    }
                };

                // 1. Try connecting to local FlashFindIndexer Windows Service via Named Pipe
                if service::try_sync_from_service(&index, &status, &stop, &excluded, &notify) {
                    return;
                }

                // 2. Try Direct NTFS USN/MFT scan if process has Administrator privilege
                if ntfs::is_elevated() {
                    let t0 = Instant::now();
                    {
                        let mut st = status.write();
                        st.mode = IndexBackendMode::DirectNtfs;
                        st.is_scanning = true;
                        st.message = "正在以 NTFS 底层引擎高速索引全盘…".into();
                    }
                    notify();

                    if let Ok((mut fresh, trackers)) = ntfs::scan_all_ntfs_volumes(&excluded, &stop) {
                        apps::index_start_menu_apps(&mut fresh);
                        fresh.propagate_noise_flags(&excluded);
                        fresh.rebuild_recent_cache();
                        fresh.shrink_to_fit();

                        let stats = fresh.stats();
                        let elapsed = t0.elapsed().as_millis() as u64;
                        let _ = save_snapshot(&fresh, &snapshot_path);
                        *index.write() = fresh;
                        {
                            let mut st = status.write();
                            st.mode = IndexBackendMode::DirectNtfs;
                            st.is_scanning = false;
                            st.last_scan_ms = elapsed;
                            st.stats = stats;
                            st.message = format!(
                                "NTFS 实时索引就绪 · {} 项 ({} ms)",
                                stats.active_entries, elapsed
                            );
                        }
                        notify();

                        // Keep monitoring live USN journal changes
                        ntfs::watch_usn_forever(trackers, index, stop, on_update);
                        return;
                    }
                }

                // 3. Portable standard-user fallback (fast two-stage Win32 FindFirstFileExW + ReadDirectoryChangesW)
                // If we already loaded a fresh local snapshot (< 6 hours old), skip redundant double-RAM full scan!
                let snapshot_is_fresh = !index.read().entries.is_empty()
                    && std::fs::metadata(&snapshot_path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .map(|age| age.as_secs() < 6 * 3600)
                        .unwrap_or(false);

                if snapshot_is_fresh {
                    let stats = index.read().stats();
                    {
                        let mut st = status.write();
                        st.mode = IndexBackendMode::PortableFallback;
                        st.is_scanning = false;
                        st.stats = stats;
                        st.message = format!("便携实时索引就绪 · {} 项 (快照秒启)", stats.active_entries);
                    }
                    notify();
                    fallback::watch_directories_forever(index, stop, on_update);
                    return;
                }

                let t0 = Instant::now();
                {
                    let mut st = status.write();
                    st.mode = IndexBackendMode::PortableFallback;
                    st.is_scanning = true;
                    st.message = "便携模式：优先扫描桌面/下载/文档…".into();
                }
                notify();

                // Stage A: Immediate hot user folders (<0.4s) so recent files appear right away
                if let Ok(mut hot) = fallback::scan_hot_user_dirs(&excluded, &stop) {
                    apps::index_start_menu_apps(&mut hot);
                    hot.propagate_noise_flags(&excluded);
                    hot.rebuild_recent_cache();
                    let hot_stats = hot.stats();
                    if index.read().entries.is_empty() {
                        *index.write() = hot;
                    }
                    {
                        let mut st = status.write();
                        st.stats = hot_stats;
                        st.message = format!(
                            "已就绪常用目录 ({} 项)，后台补全全盘索引…",
                            hot_stats.active_entries
                        );
                    }
                    notify();
                }

                // Stage B: Parallel full-drive scan across all fixed drives
                let mut full = fallback::scan_all_fixed_drives(&excluded, &stop);
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                apps::index_start_menu_apps(&mut full);
                full.propagate_noise_flags(&excluded);
                full.rebuild_recent_cache();
                full.shrink_to_fit();

                let stats = full.stats();
                let elapsed = t0.elapsed().as_millis() as u64;
                let _ = save_snapshot(&full, &snapshot_path);
                *index.write() = full;
                {
                    let mut st = status.write();
                    st.mode = IndexBackendMode::PortableFallback;
                    st.is_scanning = false;
                    st.last_scan_ms = elapsed;
                    st.stats = stats;
                    st.message = format!(
                        "便携实时索引就绪 · {} 项 ({} ms)",
                        stats.active_entries, elapsed
                    );
                }
                notify();

                // Start real-time ReadDirectoryChangesW watchers so newly saved files appear instantly
                fallback::watch_directories_forever(index, stop, on_update);
            })
            .expect("spawn indexer thread");
    }

    /// Triggers a clean full re-index in the background.
    pub fn rebuild_now(&self) {
        let index = Arc::clone(&self.index);
        let status = Arc::clone(&self.status);
        let stop = Arc::clone(&self.stop_flag);
        let snapshot_path = self.snapshot_path.clone();
        let excluded = self.excluded_dirs.clone();
        let on_update = Arc::clone(&self.on_update);

        std::thread::spawn(move || {
            let t0 = Instant::now();
            {
                let mut st = status.write();
                st.is_scanning = true;
                st.message = "正在重新扫描全盘文件…".into();
            }
            if let Some(cb) = on_update.read().as_ref() {
                cb();
            }

            let mut fresh = if ntfs::is_elevated() {
                ntfs::scan_all_ntfs_volumes(&excluded, &stop)
                    .map(|(idx, _)| idx)
                    .unwrap_or_else(|_| fallback::scan_all_fixed_drives(&excluded, &stop))
            } else {
                fallback::scan_all_fixed_drives(&excluded, &stop)
            };
            apps::index_start_menu_apps(&mut fresh);
            fresh.propagate_noise_flags(&excluded);
            fresh.rebuild_recent_cache();
            fresh.shrink_to_fit();

            let stats = fresh.stats();
            let elapsed = t0.elapsed().as_millis() as u64;
            let _ = save_snapshot(&fresh, &snapshot_path);
            *index.write() = fresh;
            {
                let mut st = status.write();
                st.is_scanning = false;
                st.last_scan_ms = elapsed;
                st.stats = stats;
                st.message = format!("索引已更新 · {} 项 ({} ms)", stats.active_entries, elapsed);
            }
            if let Some(cb) = on_update.read().as_ref() {
                cb();
            }
        });
    }
}

/// Converts Windows FILETIME (100-ns intervals since 1601-01-01) to Unix seconds (u32).
#[inline]
pub fn filetime_to_unix_secs(low: u32, high: u32) -> u32 {
    const EPOCH_DIFF_SECS: u64 = 11_644_473_600;
    let ticks = ((high as u64) << 32) | (low as u64);
    let secs = ticks / 10_000_000;
    secs.saturating_sub(EPOCH_DIFF_SECS).min(u32::MAX as u64) as u32
}
