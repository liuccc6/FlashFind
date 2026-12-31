#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod hooks;
mod preview;
mod shell_ops;
mod ui;
mod util;

use crate::ui::launcher::{notify_service_result, run_launcher};
use crate::util::to_wide;
use flashfind_indexer::service::{install_service, run_windows_service, uninstall_service};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // 1. Windows Service worker mode (`FlashFind.exe --service`)
    if args.iter().any(|a| a == "--service") {
        let _ = run_windows_service();
        return;
    }

    // 2. One-click service registration / uninstallation (elevated)
    if args.iter().any(|a| a == "--install-service") {
        notify_service_result("闪搜 FlashFind · 本地索引服务", install_service());
        return;
    }
    if args.iter().any(|a| a == "--uninstall-service") {
        notify_service_result("闪搜 FlashFind · 卸载本地服务", uninstall_service());
        return;
    }

    // 3. Benchmark / self-check CLI mode (`FlashFind.exe --bench` for automated verification)
    if args.iter().any(|a| a == "--bench") {
        run_cli_benchmark();
        return;
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        // Ensure single running GUI instance
        let mutex_name = to_wide("Global\\FlashFindSingleInstanceV1");
        let _mutex = CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr()));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CoUninitialize();
            return;
        }
    }

    let start_minimized = args.iter().any(|a| a == "--minimized");
    let _ = run_launcher(start_minimized);

    unsafe {
        CoUninitialize();
    }
}

fn run_cli_benchmark() {
    use flashfind_core::{AppConfig, SortMode};
    use flashfind_indexer::fallback::scan_hot_user_dirs;
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    let cfg = AppConfig::default();
    let stop = AtomicBool::new(false);
    let t0 = Instant::now();
    let mut idx = scan_hot_user_dirs(&cfg.excluded_dirs, &stop).unwrap_or_default();
    flashfind_indexer::apps::index_start_menu_apps(&mut idx);
    idx.propagate_noise_flags(&cfg.excluded_dirs);
    idx.rebuild_recent_cache();
    idx.shrink_to_fit();
    let scan_ms = t0.elapsed().as_millis();
    let stats = idx.stats();

    let t1 = Instant::now();
    let recent = idx.search("", SortMode::ModifiedDesc, None, false, false, true, 5, None);
    let recent_us = t1.elapsed().as_micros();

    let t2 = Instant::now();
    let pinyin_hits = idx.search("wd", SortMode::Smart, None, false, false, true, 5, None);
    let pinyin_us = t2.elapsed().as_micros();

    let ram = util::current_ram_mb();
    // Write report to temp file because release binary uses windows_subsystem="windows"
    let report = format!(
        "FlashFind Bench Report\n\
         Active Entries : {}\n\
         Index RAM Est  : {:.2} MB\n\
         Process RAM WS : {:.2} MB\n\
         Hot Scan Time  : {} ms\n\
         Recent Query   : {} us ({} hits)\n\
         Pinyin 'wd'    : {} us ({} hits)\n\
         Top Recent     : {}\n",
        stats.active_entries,
        stats.estimated_ram_bytes as f64 / (1024.0 * 1024.0),
        ram,
        scan_ms,
        recent_us,
        recent.len(),
        pinyin_us,
        pinyin_hits.len(),
        recent
            .first()
            .map(|r| r.full_path.as_str())
            .unwrap_or("(none)")
    );
    let report_path = std::env::temp_dir().join("flashfind_bench.txt");
    let _ = std::fs::write(&report_path, &report);
}
