//! Optional lightweight local Windows Service (`FlashFindIndexer`).
//!
//! Runs as LocalSystem with zero UI and zero network sockets, reading NTFS USN/MFT
//! and serving a compact snapshot to standard-user FlashFind UI instances via
//! local Named Pipe (`\\.\pipe\FlashFindIndexerV1`). This avoids UAC prompts on boot
//! while keeping drag-and-drop fully functional in the normal-privilege UI process.

use crate::{apps, ntfs, IndexBackendMode, IndexStatus};
use flashfind_core::{load_snapshot, save_snapshot, AppConfig, CompactIndex};
use parking_lot::RwLock;
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_NONE, OPEN_EXISTING,
    PIPE_ACCESS_OUTBOUND,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_service::service::{
    ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

pub const SERVICE_NAME: &str = "FlashFindIndexer";
pub const SERVICE_DISPLAY_NAME: &str = "FlashFind 极速本地文件索引服务";
pub const PIPE_NAME: &str = r"\\.\pipe\FlashFindIndexerV1";
const GENERIC_READ_FLAG: u32 = 0x8000_0000;

/// Checks if the local FlashFindIndexer Windows Service is currently running.
pub fn is_service_running() -> bool {
    let Ok(mgr) = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT) else {
        return false;
    };
    let Ok(svc) = mgr.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS) else {
        return false;
    };
    svc.query_status()
        .map(|s| s.current_state == ServiceState::Running)
        .unwrap_or(false)
}

/// Checks if the service is installed (running or stopped).
pub fn is_service_installed() -> bool {
    let Ok(mgr) = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT) else {
        return false;
    };
    mgr.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS)
        .is_ok()
}

/// Installs and starts `FlashFindIndexer` service pointing to the current `flashfind.exe --service`.
/// Requires Administrator privileges.
pub fn install_service() -> Result<(), String> {
    let exe_path = std::env::current_exe().map_err(|e| e.to_string())?;
    let mgr = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .map_err(|e| format!("无法打开服务管理器（请以管理员权限运行）: {e}"))?;

    if let Ok(existing) = mgr.open_service(SERVICE_NAME, ServiceAccess::START | ServiceAccess::QUERY_STATUS) {
        if existing.query_status().map(|s| s.current_state != ServiceState::Running).unwrap_or(true) {
            let _ = existing.start(&[] as &[&str]);
        }
        return Ok(());
    }

    let info = ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from(SERVICE_DISPLAY_NAME),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe_path,
        launch_arguments: vec![OsString::from("--service")],
        dependencies: vec![],
        account_name: None, // LocalSystem
        account_password: None,
    };
    let svc = mgr
        .create_service(&info, ServiceAccess::CHANGE_CONFIG | ServiceAccess::START)
        .map_err(|e| format!("创建服务失败: {e}"))?;
    let _ = svc.set_description("FlashFind 离线 NTFS MFT/USN 极速本地文件索引服务（零联网）");
    svc.start(&[] as &[&str])
        .map_err(|e| format!("服务已注册但启动失败: {e}"))?;
    Ok(())
}

/// Stops and removes the `FlashFindIndexer` Windows Service.
pub fn uninstall_service() -> Result<(), String> {
    let mgr = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|e| format!("无法打开服务管理器: {e}"))?;
    let svc = mgr
        .open_service(
            SERVICE_NAME,
            ServiceAccess::STOP | ServiceAccess::DELETE | ServiceAccess::QUERY_STATUS,
        )
        .map_err(|e| format!("服务未安装或权限不足: {e}"))?;
    let _ = svc.stop();
    std::thread::sleep(Duration::from_millis(400));
    svc.delete().map_err(|e| format!("卸载服务失败: {e}"))?;
    Ok(())
}

/// Attempts to sync full NTFS index from the running local service via Named Pipe.
/// Returns `true` if connected and synced (and spawns periodic/live re-sync).
pub fn try_sync_from_service<F: Fn()>(
    index: &Arc<RwLock<CompactIndex>>,
    status: &Arc<RwLock<IndexStatus>>,
    stop: &Arc<AtomicBool>,
    excluded: &[String],
    notify: &F,
) -> bool {
    let pipe_w: Vec<u16> = PIPE_NAME.encode_utf16().chain(std::iter::once(0)).collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(pipe_w.as_ptr()),
            GENERIC_READ_FLAG,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    };
    let Ok(h) = handle else {
        return false;
    };
    if h == INVALID_HANDLE_VALUE {
        return false;
    }

    let t0 = Instant::now();
    {
        let mut st = status.write();
        st.mode = IndexBackendMode::ServicePipe;
        st.is_scanning = true;
        st.message = "正在从本地索引服务同步 NTFS 快照…".into();
    }
    notify();

    let tmp_path = AppConfig::default_data_dir().join("service_rx.ffdb");
    if let Some(parent) = tmp_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let read_ok = receive_pipe_to_file(h, &tmp_path);
    unsafe {
        let _ = CloseHandle(h);
    }
    if !read_ok {
        return false;
    }

    let Ok(mut loaded) = load_snapshot(&tmp_path) else {
        return false;
    };
    let _ = std::fs::remove_file(&tmp_path);

    apps::index_start_menu_apps(&mut loaded);
    loaded.propagate_noise_flags(excluded);
    loaded.rebuild_recent_cache();
    loaded.shrink_to_fit();

    let stats = loaded.stats();
    let elapsed = t0.elapsed().as_millis() as u64;
    *index.write() = loaded;
    {
        let mut st = status.write();
        st.mode = IndexBackendMode::ServicePipe;
        st.is_scanning = false;
        st.last_scan_ms = elapsed;
        st.stats = stats;
        st.message = format!(
            "本地服务 NTFS 就绪 · {} 项 ({} ms)",
            stats.active_entries, elapsed
        );
    }
    notify();

    // Also attach standard-user directory watcher for instant newly-saved file feedback
    let idx_clone = Arc::clone(index);
    let stop_clone = Arc::clone(stop);
    let empty_cb: Arc<RwLock<Option<Box<dyn Fn() + Send + Sync>>>> = Arc::new(RwLock::new(None));
    crate::fallback::watch_directories_forever(idx_clone, stop_clone, empty_cb);
    true
}

fn receive_pipe_to_file(handle: HANDLE, dest: &PathBuf) -> bool {
    use std::os::windows::io::FromRawHandle;
    // Wrap handle temporarily for clean buffered reading, then forget so caller closes it
    let mut pipe_file = unsafe { File::from_raw_handle(handle.0 as _) };
    let mut out = match File::create(dest) {
        Ok(f) => f,
        Err(_) => {
            std::mem::forget(pipe_file);
            return false;
        }
    };
    let mut len_buf = [0u8; 8];
    let ok = if pipe_file.read_exact(&mut len_buf).is_ok() {
        let total = u64::from_le_bytes(len_buf);
        let mut remaining = total;
        let mut chunk = vec![0u8; 128 * 1024];
        let mut all_ok = total > 0 && total < 512 * 1024 * 1024;
        while all_ok && remaining > 0 {
            let to_read = (remaining as usize).min(chunk.len());
            match pipe_file.read(&mut chunk[..to_read]) {
                Ok(0) => {
                    all_ok = false;
                    break;
                }
                Ok(n) => {
                    if out.write_all(&chunk[..n]).is_err() {
                        all_ok = false;
                        break;
                    }
                    remaining -= n as u64;
                }
                Err(_) => {
                    all_ok = false;
                    break;
                }
            }
        }
        all_ok
    } else {
        false
    };
    std::mem::forget(pipe_file);
    ok
}

// ---------- Windows Service Entry Point ----------

define_windows_service!(ffi_service_main, service_main_entry);

pub fn run_windows_service() -> Result<(), String> {
    service_dispatcher::start(SERVICE_NAME, ffi_service_main).map_err(|e| e.to_string())
}

fn service_main_entry(_args: Vec<OsString>) {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_handler = Arc::clone(&stop);

    let event_handler = move |control| -> ServiceControlHandlerResult {
        match control {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                stop_handler.store(true, Ordering::Relaxed);
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        }
    };

    let Ok(status_handle) = service_control_handler::register(SERVICE_NAME, event_handler) else {
        return;
    };

    let _ = status_handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::Running,
        controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    });

    run_service_worker(stop);

    let _ = status_handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::Stopped,
        controls_accepted: ServiceControlAccept::empty(),
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    });
}

fn run_service_worker(stop: Arc<AtomicBool>) {
    let excluded = AppConfig::default().excluded_dirs;
    let index = Arc::new(RwLock::new(CompactIndex::new()));

    // Initial full NTFS scan
    let trackers = match ntfs::scan_all_ntfs_volumes(&excluded, &stop) {
        Ok((mut idx, trackers)) => {
            idx.rebuild_recent_cache();
            idx.shrink_to_fit();
            *index.write() = idx;
            trackers
        }
        Err(_) => Vec::new(),
    };

    // Background USN watcher thread
    let usn_idx = Arc::clone(&index);
    let usn_stop = Arc::clone(&stop);
    let no_cb: Arc<RwLock<Option<Box<dyn Fn() + Send + Sync>>>> = Arc::new(RwLock::new(None));
    std::thread::spawn(move || {
        if !trackers.is_empty() {
            ntfs::watch_usn_forever(trackers, usn_idx, usn_stop, no_cb);
        }
    });

    // Local Named Pipe server loop (serves snapshot bytes to standard-user FlashFind UI)
    let pipe_w: Vec<u16> = PIPE_NAME.encode_utf16().chain(std::iter::once(0)).collect();
    let cache_file = std::env::temp_dir().join("flashfind_svc_snapshot.ffdb");

    while !stop.load(Ordering::Relaxed) {
        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(pipe_w.as_ptr()),
                PIPE_ACCESS_OUTBOUND,
                PIPE_TYPE_BYTE | PIPE_WAIT,
                4,
                256 * 1024,
                4096,
                0,
                None,
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        let connected = unsafe { ConnectNamedPipe(pipe, None).is_ok() };
        if connected && !stop.load(Ordering::Relaxed) {
            let ok = {
                let guard = index.read();
                save_snapshot(&guard, &cache_file).is_ok()
            };
            if ok {
                if let Ok(bytes) = std::fs::read(&cache_file) {
                    send_bytes_over_pipe(pipe, &bytes);
                }
            }
            unsafe {
                let _ = DisconnectNamedPipe(pipe);
            }
        }
        unsafe {
            let _ = CloseHandle(pipe);
        }
    }
}

fn send_bytes_over_pipe(pipe: HANDLE, bytes: &[u8]) {
    use std::os::windows::io::FromRawHandle;
    let mut f = unsafe { File::from_raw_handle(pipe.0 as _) };
    let _ = f.write_all(&(bytes.len() as u64).to_le_bytes());
    let _ = f.write_all(bytes);
    let _ = f.flush();
    std::mem::forget(f);
}
