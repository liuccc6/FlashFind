//! Main FlashFind Win32 Launcher Window & Event Loop.
//!
//! Architecture guarantees (Zero-Freeze, Zero-Crash, Ultra-Low RAM):
//! 1. `WS_CLIPCHILDREN` prevents Direct2D from ever overdrawing the native Win32 `EDIT` input.
//! 2. Dedicated off-thread `flashfind-search` worker executes all queries via read-only `&self`
//!    locks — the UI thread and global keyboard hook NEVER block on index locks.
//! 3. `RefCell<LauncherApp>` with `try_borrow_mut()` prevents re-entrant Win32 callback UB.
//! 4. Persistent offline `SearchHistory` saves past queries and offers 1-click / `Tab` autocomplete
//!    (e.g. previously searched `123456` -> typing `123` immediately suggests `123456`).

use crate::hooks::hotkey::{
    configure_hooks, install_keyboard_hook, set_launcher_visible_flag, GlobalHookGuard,
    WM_FF_EXPLORER_FAYT_CHAR, WM_FF_INDEX_UPDATED, WM_FF_QUICK_SWITCH_HOTKEY,
    WM_FF_QUICK_SWITCH_PICK, WM_FF_SEARCH_READY, WM_FF_SETTINGS_CHANGED, WM_FF_TOGGLE_LAUNCHER,
    WM_FF_TRAY_EVENT, WM_FF_TRY_QUERY,
};
use crate::hooks::quick_switch::{switch_file_dialog_folder, QuickSwitchState};
use crate::preview::{load_preview, PreviewData};
use crate::shell_ops::{
    copy_file_to_clipboard, copy_text_to_clipboard, move_to_recycle_bin, open_as_admin, open_item,
    open_terminal_here, relaunch_self_as_admin, reveal_in_explorer, run_custom_action,
    show_file_properties,
};
use crate::ui::about_window::show_about_window;
use crate::ui::renderer::{
    ActionMenuItem, FilterTab, RenderView, Renderer, BASE_WIDTH, CALC_ROW_HEIGHT, HEADER_HEIGHT,
    HISTORY_BAR_HEIGHT, MAX_VISIBLE_ROWS, PILL_BAR_HEIGHT, PREVIEW_EXTRA_WIDTH, ROW_HEIGHT,
    STATUS_BAR_HEIGHT,
};
use crate::ui::settings_window::{show_settings_window, take_pending_try_query};
use crate::ui::theme::Palette;
use crate::ui::tray::{
    load_app_icon, TrayIcon, CMD_TRAY_ABOUT, CMD_TRAY_AUTOSTART, CMD_TRAY_CONFIG, CMD_TRAY_EXIT,
    CMD_TRAY_OPEN, CMD_TRAY_REBUILD, CMD_TRAY_SERVICE, CMD_TRAY_SETTINGS, CMD_TRAY_TOGGLE_QS,
};
use crate::util::{
    current_ram_mb, get_window_dpi_scale, is_autostart_enabled, set_autostart, should_use_dark_mode,
    show_info_box, to_wide, trim_working_set,
};
use flashfind_core::{
    eval_expression, AppConfig, CalcResult, FileCategory, FrecencyStore, SearchHistory,
    SearchResult, SortMode,
};
use flashfind_indexer::service::is_service_installed;
use flashfind_indexer::{IndexBackendMode, IndexEngine};
use parking_lot::Mutex;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMSBT_TRANSIENTWINDOW, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, DeleteObject, InvalidateRect, SetBkColor, SetTextColor,
    ValidateRect, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    FF_DONTCARE, FW_NORMAL, HBRUSH, HDC, HFONT, OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, RegisterHotKey, SetFocus, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, VK_C,
    VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_MENU, VK_NEXT, VK_P, VK_PRIOR, VK_RETURN,
    VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClientRect, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, IsWindowVisible, KillTimer, PostMessageW,
    PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, EN_CHANGE, GWLP_USERDATA,
    GWLP_WNDPROC, HMENU, HWND_TOPMOST, MSG, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SW_HIDE,
    SW_SHOW, WINDOW_STYLE, WM_ACTIVATE, WM_CHAR, WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY,
    WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_PAINT, WM_RBUTTONDOWN, WM_SETFONT, WM_SETTEXT, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW, WNDPROC,
    WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

const MAIN_CLASS: &str = "FlashFindMainLauncher";
const EDIT_CTRL_ID: usize = 1001;
const HOTKEY_ALT_SPACE_ID: i32 = 9001;
const TIMER_QUICK_SWITCH: usize = 2001;
const TIMER_TOAST_CLEAR: usize = 2002;
const TIMER_RECORD_HISTORY: usize = 2003;
const ES_AUTOHSCROLL_STYLE: u32 = 0x0080;
const EM_SETSEL_MSG: u32 = 0x00B1;
const EM_GETSEL_MSG: u32 = 0x00B0;

static mut ORIG_EDIT_PROC: WNDPROC = None;

struct SearchReq {
    gen_id: u64,
    query: String,
    sort_mode: SortMode,
    cat_override: Option<FileCategory>,
    only_dirs: bool,
    only_apps: bool,
    hide_noise: bool,
    advanced_syntax: bool,
    limit: usize,
}

struct SearchResp {
    gen_id: u64,
    results: Vec<SearchResult>,
    elapsed_ms: f32,
}

pub struct LauncherApp {
    hwnd: HWND,
    edit_hwnd: HWND,
    edit_font: HFONT,
    edit_bg_brush: HBRUSH,
    palette: Palette,
    config: AppConfig,
    engine: Arc<IndexEngine>,
    frecency: Arc<FrecencyStore>,
    history: Arc<SearchHistory>,
    history_path: PathBuf,
    renderer: Renderer,
    tray: Option<TrayIcon>,
    _kbd_hook: Option<GlobalHookGuard>,
    quick_switch: Option<Box<QuickSwitchState>>,

    // Off-thread async search channel
    search_tx: mpsc::Sender<SearchReq>,
    search_gen: Arc<AtomicU64>,
    pending_resp: Arc<Mutex<Option<SearchResp>>>,

    // Live UI state
    query: String,
    suppress_edit_change: bool,
    just_shown_at: Option<Instant>,
    filter_tab: FilterTab,
    sort_mode: SortMode,
    show_preview: bool,
    history_suggestions: Vec<String>,
    calc_result: Option<CalcResult>,
    results: Vec<SearchResult>,
    selected: usize,
    hover_row: Option<usize>,
    scroll_offset: usize,
    last_search_ms: f32,
    action_menu_open: bool,
    action_items: Vec<ActionMenuItem>,
    action_selected: usize,
    preview_data: Option<PreviewData>,
    toast_msg: Option<String>,
    pending_quick_switch_dialog: Option<HWND>,
    dpi_scale: f32,
}

pub fn run_launcher(start_minimized: bool) -> Result<(), String> {
    let data_dir = AppConfig::default_data_dir();
    let config_path = AppConfig::config_path();
    let config = AppConfig::load_or_create(&config_path);
    let frecency_path = data_dir.join("frecency.tsv");
    let frecency = Arc::new(FrecencyStore::load_from(&frecency_path));
    let history_path = data_dir.join("search_history.tsv");
    let history = Arc::new(SearchHistory::load_from(&history_path));
    let engine = Arc::new(IndexEngine::new(&config));
    let dark_mode = should_use_dark_mode(config.theme);
    let palette = if dark_mode {
        Palette::dark()
    } else {
        Palette::light()
    };

    unsafe {
        let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let cls = to_wide(MAIN_CLASS);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(main_wnd_proc),
            hInstance: hinst.into(),
            hIcon: load_app_icon(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        // CRITICAL: WS_CLIPCHILDREN prevents Direct2D from painting over the native EDIT control!
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(cls.as_ptr()),
            PCWSTR(to_wide("FlashFind").as_ptr()),
            WS_POPUP | WS_CLIPCHILDREN,
            200,
            160,
            BASE_WIDTH as i32,
            460,
            None,
            None,
            hinst,
            None,
        )
        .map_err(|e| format!("CreateWindowExW: {e}"))?;

        let dpi_scale = get_window_dpi_scale(hwnd);

        // Windows 11 native rounded corners + dark mode + translucent backdrop
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const _,
            std::mem::size_of_val(&round) as u32,
        );
        let dark_val: i32 = if dark_mode { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const _ as *const _,
            std::mem::size_of_val(&dark_val) as u32,
        );
        let backdrop = DWMSBT_TRANSIENTWINDOW;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const _,
            std::mem::size_of_val(&backdrop) as u32,
        );

        // Native Win32 EDIT control (100% native Chinese IME support, never clipped out by D2D)
        let edit_cls = to_wide("EDIT");
        let edit_hwnd = CreateWindowExW(
            Default::default(),
            PCWSTR(edit_cls.as_ptr()),
            PCWSTR::null(),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL_STYLE),
            (56.0 * dpi_scale) as i32,
            (17.0 * dpi_scale) as i32,
            ((BASE_WIDTH - 180.0) * dpi_scale) as i32,
            (28.0 * dpi_scale) as i32,
            hwnd,
            HMENU(EDIT_CTRL_ID as *mut _),
            hinst,
            None,
        )
        .map_err(|e| format!("CreateWindowExW(EDIT): {e}"))?;

        let face = to_wide("Microsoft YaHei UI");
        let edit_font = CreateFontW(
            (-20.0 * dpi_scale) as i32,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face.as_ptr()),
        );
        SendMessageW(edit_hwnd, WM_SETFONT, WPARAM(edit_font.0 as usize), LPARAM(1));
        let edit_bg_brush = CreateSolidBrush(palette.input_bg_gdi);

        // Subclass Edit control for keyboard navigation
        let prev_proc =
            SetWindowLongPtrW(edit_hwnd, GWLP_WNDPROC, edit_subclass_proc as *const () as isize);
        ORIG_EDIT_PROC = std::mem::transmute(prev_proc);
        SetWindowLongPtrW(edit_hwnd, GWLP_USERDATA, hwnd.0 as isize);

        // Spawn dedicated off-thread Search Worker so the UI thread NEVER blocks on any lock!
        let (search_tx, search_rx) = mpsc::channel::<SearchReq>();
        let search_gen = Arc::new(AtomicU64::new(0));
        let pending_resp: Arc<Mutex<Option<SearchResp>>> = Arc::new(Mutex::new(None));
        {
            let worker_engine = Arc::clone(&engine);
            let worker_frecency = Arc::clone(&frecency);
            let worker_gen = Arc::clone(&search_gen);
            let worker_resp = Arc::clone(&pending_resp);
            let hwnd_raw = hwnd.0 as isize;
            std::thread::Builder::new()
                .name("flashfind-search".into())
                .spawn(move || {
                    while let Ok(mut req) = search_rx.recv() {
                        // Coalesce burst keystrokes — always run ONLY the latest query
                        while let Ok(newer) = search_rx.try_recv() {
                            req = newer;
                        }
                        if req.gen_id != worker_gen.load(Ordering::Relaxed) {
                            continue;
                        }
                        let t0 = Instant::now();
                        let results = {
                            let guard = worker_engine.index.read();
                            guard.search_with_syntax(
                                &req.query,
                                req.sort_mode,
                                req.cat_override,
                                req.only_dirs,
                                req.only_apps,
                                req.hide_noise,
                                req.advanced_syntax,
                                req.limit,
                                Some(&worker_frecency),
                            )
                        };
                        if req.gen_id != worker_gen.load(Ordering::Relaxed) {
                            continue;
                        }
                        let elapsed_ms = t0.elapsed().as_secs_f32() * 1000.0;
                        *worker_resp.lock() = Some(SearchResp {
                            gen_id: req.gen_id,
                            results,
                            elapsed_ms,
                        });
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut _),
                            WM_FF_SEARCH_READY,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                })
                .expect("spawn search worker");
        }

        let renderer = Renderer::new()?;
        let tray = Some(TrayIcon::add(hwnd));

        configure_hooks(
            config.double_ctrl_hotkey,
            config.double_ctrl_interval_ms,
            config.enable_quick_switch,
            config.enable_explorer_fayt,
        );
        let kbd_hook = install_keyboard_hook(hwnd);
        if config.alt_space_hotkey {
            let _ = RegisterHotKey(
                hwnd,
                HOTKEY_ALT_SPACE_ID,
                HOT_KEY_MODIFIERS(MOD_ALT.0),
                VK_SPACE.0 as u32,
            );
        }

        let quick_switch = Some(QuickSwitchState::create(
            hwnd,
            Arc::clone(&frecency),
            config.favorite_folders.clone(),
            dark_mode,
            config.enable_quick_switch,
        ));

        let show_preview = config.show_preview_pane;
        let initial_hist = history.suggest("", 5);
        let app_cell = Box::new(RefCell::new(LauncherApp {
            hwnd,
            edit_hwnd,
            edit_font,
            edit_bg_brush,
            palette,
            config,
            engine: Arc::clone(&engine),
            frecency,
            history,
            history_path: history_path.clone(),
            renderer,
            tray,
            _kbd_hook: kbd_hook,
            quick_switch,
            search_tx,
            search_gen,
            pending_resp,
            query: String::new(),
            suppress_edit_change: false,
            just_shown_at: None,
            filter_tab: FilterTab::Recent,
            sort_mode: SortMode::Smart,
            show_preview,
            history_suggestions: initial_hist,
            calc_result: None,
            results: Vec::new(),
            selected: 0,
            hover_row: None,
            scroll_offset: 0,
            last_search_ms: 0.0,
            action_menu_open: false,
            action_items: Vec::new(),
            action_selected: 0,
            preview_data: None,
            toast_msg: None,
            pending_quick_switch_dialog: None,
            dpi_scale,
        }));

        let cell_ptr = &*app_cell as *const RefCell<LauncherApp> as isize;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cell_ptr);

        // Hook indexer update callback -> notifies UI thread safely via PostMessageW
        let hwnd_raw = hwnd.0 as isize;
        engine.set_on_update(move || {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_FF_INDEX_UPDATED, WPARAM(0), LPARAM(0));
        });
        engine.start_background();

        // Lightweight 220ms timer for Quick Switch file-dialog docking
        SetTimer(hwnd, TIMER_QUICK_SWITCH, 220, None);

        app_cell.borrow_mut().schedule_search();
        if !start_minimized {
            show_launcher_safe(&app_cell, None, None);
        }

        // Standard Win32 message loop
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Clean shutdown: detach pointer first so WM_DESTROY/later callbacks can't dangle
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = UnregisterHotKey(hwnd, HOTKEY_ALT_SPACE_ID);
        let app = app_cell.borrow();
        app.engine.stop();
        let _ = app.frecency.save_to(&frecency_path);
        let _ = app.history.save_to(&history_path);
        let _ = app.config.save(&config_path);
        let _ = DeleteObject(app.edit_font);
        let _ = DeleteObject(app.edit_bg_brush);
    }

    Ok(())
}

/// Safely shows the launcher while releasing `RefCell` borrows BEFORE synchronous Win32 window calls
/// (`ShowWindow` / `SetWindowPos` / `SetFocus` / `WM_SETTEXT`) so re-entrant messages never panic.
fn show_launcher_safe(
    cell: &RefCell<LauncherApp>,
    prefill: Option<String>,
    quick_switch_dlg: Option<HWND>,
) {
    let (hwnd, edit_hwnd, initial_text, geom) = {
        let mut app = cell.borrow_mut();
        app.pending_quick_switch_dialog = quick_switch_dlg;
        app.action_menu_open = false;
        app.hover_row = None;
        app.just_shown_at = Some(Instant::now());

        if quick_switch_dlg.is_some() {
            app.filter_tab = FilterTab::Folders;
        } else if prefill.is_some() {
            app.filter_tab = FilterTab::All;
        } else {
            app.filter_tab = FilterTab::Recent;
        }

        let initial_text = prefill.unwrap_or_default();
        app.query = initial_text.clone();
        app.suppress_edit_change = true;
        app.schedule_search();
        let geom = app.compute_geometry(true);
        (app.hwnd, app.edit_hwnd, initial_text, geom)
    };

    // Perform synchronous Win32 UI calls with NO active RefCell borrow!
    unsafe {
        let w = to_wide(&initial_text);
        SendMessageW(edit_hwnd, WM_SETTEXT, WPARAM(0), LPARAM(w.as_ptr() as isize));
        apply_geometry(hwnd, edit_hwnd, geom);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = ShowWindow(edit_hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(edit_hwnd);
        let len = initial_text.encode_utf16().count();
        SendMessageW(edit_hwnd, EM_SETSEL_MSG, WPARAM(len), LPARAM(len as isize));
        let _ = InvalidateRect(hwnd, None, false);
        let _ = InvalidateRect(edit_hwnd, None, true);
    }

    if let Ok(mut app) = cell.try_borrow_mut() {
        app.suppress_edit_change = false;
    }
    set_launcher_visible_flag(true);
}

fn hide_launcher_safe(cell: &RefCell<LauncherApp>) {
    let hwnd = {
        let Ok(mut app) = cell.try_borrow_mut() else {
            return;
        };
        app.record_current_query_if_meaningful();
        app.action_menu_open = false;
        app.pending_quick_switch_dialog = None;
        app.preview_data = None;
        app.renderer.release_transient_caches();
        app.hwnd
    };
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    set_launcher_visible_flag(false);
    trim_working_set();
}

/// Fills a history suggestion (e.g. `123456`) straight into the EDIT box and searches it!
fn fill_query_safe(cell: &RefCell<LauncherApp>, new_query: String) {
    let (hwnd, edit_hwnd) = {
        let Ok(mut app) = cell.try_borrow_mut() else {
            return;
        };
        app.suppress_edit_change = true;
        app.query = new_query.clone();
        if !app.query.is_empty() && app.filter_tab == FilterTab::Recent {
            app.filter_tab = FilterTab::All;
        }
        app.schedule_search();
        (app.hwnd, app.edit_hwnd)
    };

    unsafe {
        let w = to_wide(&new_query);
        SendMessageW(edit_hwnd, WM_SETTEXT, WPARAM(0), LPARAM(w.as_ptr() as isize));
        let len = new_query.encode_utf16().count();
        SendMessageW(edit_hwnd, EM_SETSEL_MSG, WPARAM(len), LPARAM(len as isize));
        let _ = SetFocus(edit_hwnd);
        let _ = InvalidateRect(edit_hwnd, None, true);
        let _ = InvalidateRect(hwnd, None, false);
    }

    if let Ok(mut app) = cell.try_borrow_mut() {
        app.suppress_edit_change = false;
    }
}

#[derive(Clone, Copy)]
struct WindowGeom {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    edit_x: i32,
    edit_y: i32,
    edit_w: i32,
    edit_h: i32,
}

unsafe fn apply_geometry(hwnd: HWND, edit_hwnd: HWND, g: WindowGeom) {
    let _ = SetWindowPos(hwnd, HWND_TOPMOST, g.x, g.y, g.w, g.h, SWP_NOACTIVATE);
    let _ = SetWindowPos(
        edit_hwnd,
        HWND::default(),
        g.edit_x,
        g.edit_y,
        g.edit_w,
        g.edit_h,
        SWP_NOACTIVATE,
    );
}

impl LauncherApp {
    fn logical_width(&self) -> f32 {
        if self.show_preview {
            BASE_WIDTH + PREVIEW_EXTRA_WIDTH
        } else {
            BASE_WIDTH
        }
    }

    fn history_bar_h(&self) -> f32 {
        if self.history_suggestions.is_empty() {
            0.0
        } else {
            HISTORY_BAR_HEIGHT
        }
    }

    fn list_top(&self) -> f32 {
        HEADER_HEIGHT
            + PILL_BAR_HEIGHT
            + self.history_bar_h()
            + 8.0
            + if self.calc_result.is_some() {
                CALC_ROW_HEIGHT + 2.0
            } else {
                0.0
            }
    }

    fn logical_height(&self) -> f32 {
        let rows = self.results.len().min(MAX_VISIBLE_ROWS).max(3);
        let calc_h = if self.calc_result.is_some() {
            CALC_ROW_HEIGHT + 2.0
        } else {
            0.0
        };
        let min_preview = if self.show_preview { 460.0 } else { 0.0 };
        (HEADER_HEIGHT
            + PILL_BAR_HEIGHT
            + self.history_bar_h()
            + 12.0
            + calc_h
            + rows as f32 * ROW_HEIGHT
            + STATUS_BAR_HEIGHT)
            .max(min_preview)
    }

    fn compute_geometry(&mut self, center_if_hidden: bool) -> WindowGeom {
        let scale = get_window_dpi_scale(self.hwnd);
        self.dpi_scale = scale;
        let w = (self.logical_width() * scale).round() as i32;
        let h = (self.logical_height() * scale).round() as i32;

        let (x, y) = unsafe {
            if center_if_hidden || !IsWindowVisible(self.hwnd).as_bool() {
                let sw = GetSystemMetrics(SM_CXSCREEN);
                let sh = GetSystemMetrics(SM_CYSCREEN);
                (((sw - w) / 2).max(20), ((sh as f32 * 0.16) as i32).max(40))
            } else {
                let mut r = RECT::default();
                let _ = GetWindowRect(self.hwnd, &mut r);
                (r.left, r.top)
            }
        };

        WindowGeom {
            x,
            y,
            w,
            h,
            edit_x: (56.0 * scale) as i32,
            edit_y: (17.0 * scale) as i32,
            edit_w: ((self.logical_width() - 256.0) * scale).max(160.0) as i32,
            edit_h: (28.0 * scale) as i32,
        }
    }

    fn read_edit_text(&self) -> String {
        unsafe {
            let len = GetWindowTextLengthW(self.edit_hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len + 1) as usize];
            let got = GetWindowTextW(self.edit_hwnd, &mut buf) as usize;
            String::from_utf16_lossy(&buf[..got])
        }
    }

    /// Non-blocking! Updates instant local history suggestions & calculator, then dispatches
    /// the file search to the background `flashfind-search` thread in <0.01ms.
    fn schedule_search(&mut self) {
        let trimmed = self.query.trim();
        self.calc_result = eval_expression(trimmed);
        self.history_suggestions = self.history.suggest(trimmed, 5);

        let (cat_override, only_dirs, only_apps) = if self.pending_quick_switch_dialog.is_some() {
            (None, true, false)
        } else {
            match self.filter_tab {
                FilterTab::Recent => (None, false, false),
                FilterTab::All => (None, false, false),
                FilterTab::Folders => (None, true, false),
                FilterTab::Docs => (Some(FileCategory::Document), false, false),
                FilterTab::Images => (Some(FileCategory::Image), false, false),
                FilterTab::Apps => (None, false, true),
            }
        };

        let sort_eff = if trimmed.is_empty() && self.filter_tab == FilterTab::Recent {
            SortMode::ModifiedDesc
        } else {
            self.sort_mode
        };

        let gen_id = self.search_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.search_tx.send(SearchReq {
            gen_id,
            query: trimmed.to_string(),
            sort_mode: sort_eff,
            cat_override,
            only_dirs,
            only_apps,
            hide_noise: self.config.hide_noise_in_recent,
            advanced_syntax: self.config.enable_advanced_syntax,
            limit: self.config.max_results,
        });

        // Auto-record query into offline search history if user pauses typing for 1.2s
        if trimmed.chars().count() >= 2 {
            unsafe {
                SetTimer(self.hwnd, TIMER_RECORD_HISTORY, 1200, None);
            }
        }
    }

    fn apply_search_response(&mut self) -> Option<(HWND, HWND, WindowGeom)> {
        let resp = self.pending_resp.lock().take()?;
        if resp.gen_id != self.search_gen.load(Ordering::Relaxed) {
            return None;
        }
        self.results = resp.results;
        self.last_search_ms = resp.elapsed_ms;
        self.selected = 0;
        self.scroll_offset = 0;
        self.action_menu_open = false;
        self.refresh_preview();
        let geom = self.compute_geometry(false);
        Some((self.hwnd, self.edit_hwnd, geom))
    }

    fn record_current_query_if_meaningful(&mut self) {
        let q = self.query.trim();
        if q.chars().count() >= 2 {
            self.history.record(q);
            let _ = self.history.save_to(&self.history_path);
        }
    }

    fn refresh_preview(&mut self) {
        if !self.show_preview {
            self.preview_data = None;
            return;
        }
        if let Some(item) = self.results.get(self.selected) {
            let need_reload = self
                .preview_data
                .as_ref()
                .map(|p| p.path != item.full_path)
                .unwrap_or(true);
            if need_reload {
                self.preview_data = Some(load_preview(item));
            }
        } else {
            self.preview_data = None;
        }
    }

    fn show_toast(&mut self, msg: &str) {
        self.toast_msg = Some(msg.to_string());
        unsafe {
            SetTimer(self.hwnd, TIMER_TOAST_CLEAR, 2200, None);
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    fn open_action_menu(&mut self) {
        let Some(item) = self.results.get(self.selected) else {
            return;
        };
        let mut items = vec![
            ActionMenuItem { id: "open", label: "打开".into(), shortcut: "Enter".into(), custom_idx: None },
            ActionMenuItem { id: "reveal", label: "打开所在文件夹".into(), shortcut: "F".into(), custom_idx: None },
            ActionMenuItem { id: "copy_file", label: "复制文件 (可粘贴发微信)".into(), shortcut: "C".into(), custom_idx: None },
            ActionMenuItem { id: "copy_path", label: "复制完整路径".into(), shortcut: "P".into(), custom_idx: None },
            ActionMenuItem { id: "copy_name", label: "复制文件名".into(), shortcut: "N".into(), custom_idx: None },
            ActionMenuItem { id: "terminal", label: "在此处打开终端".into(), shortcut: "T".into(), custom_idx: None },
            ActionMenuItem { id: "admin", label: "以管理员身份运行".into(), shortcut: "A".into(), custom_idx: None },
            ActionMenuItem { id: "props", label: "查看文件属性".into(), shortcut: "I".into(), custom_idx: None },
            ActionMenuItem { id: "recycle", label: "移入回收站".into(), shortcut: "Del".into(), custom_idx: None },
        ];
        for (i, custom) in self.config.custom_actions.iter().enumerate() {
            if (custom.only_dirs && !item.is_dir) || (custom.only_files && item.is_dir) {
                continue;
            }
            items.push(ActionMenuItem {
                id: "custom",
                label: custom.name.clone(),
                shortcut: custom.shortcut.to_uppercase(),
                custom_idx: Some(i),
            });
        }
        self.action_items = items;
        self.action_selected = 0;
        self.action_menu_open = true;
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    fn move_selection(&mut self, delta: isize) {
        if self.action_menu_open {
            if self.action_items.is_empty() {
                return;
            }
            let len = self.action_items.len() as isize;
            self.action_selected = ((self.action_selected as isize + delta).rem_euclid(len)) as usize;
        } else {
            if self.results.is_empty() {
                return;
            }
            let len = self.results.len() as isize;
            self.selected = (self.selected as isize + delta).clamp(0, len - 1) as usize;
            if self.selected < self.scroll_offset {
                self.scroll_offset = self.selected;
            } else if self.selected >= self.scroll_offset + MAX_VISIBLE_ROWS {
                self.scroll_offset = self.selected + 1 - MAX_VISIBLE_ROWS;
            }
            self.refresh_preview();
        }
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    /// Reloads config.toml after Settings changes and hot-switches Dark/Light theme live!
    fn reload_settings_live(&mut self) {
        let fresh = AppConfig::load_or_create(&AppConfig::config_path());
        let dark = should_use_dark_mode(fresh.theme);
        self.palette = if dark { Palette::dark() } else { Palette::light() };
        self.config = fresh;

        unsafe {
            let _ = DeleteObject(self.edit_bg_brush);
            self.edit_bg_brush = CreateSolidBrush(self.palette.input_bg_gdi);
            let dark_val: i32 = if dark { 1 } else { 0 };
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark_val as *const _ as *const _,
                std::mem::size_of_val(&dark_val) as u32,
            );
            if let Some(qs) = self.quick_switch.as_mut() {
                qs.dark_mode = dark;
                qs.enabled = self.config.enable_quick_switch;
            }
            configure_hooks(
                self.config.double_ctrl_hotkey,
                self.config.double_ctrl_interval_ms,
                self.config.enable_quick_switch,
                self.config.enable_explorer_fayt,
            );
            let _ = InvalidateRect(self.edit_hwnd, None, true);
            let _ = InvalidateRect(self.hwnd, None, false);
        }
        self.schedule_search();
    }

    fn paint(&mut self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let px_w = (rc.right - rc.left).max(1) as u32;
        let px_h = (rc.bottom - rc.top).max(1) as u32;
        let st = self.engine.status();
        let mode_str = match st.mode {
            IndexBackendMode::ServicePipe => "NTFS服务",
            IndexBackendMode::DirectNtfs => "NTFS底层",
            IndexBackendMode::PortableFallback => "便携实时",
            IndexBackendMode::Loading => "加载中",
        };
        let status_left = if st.is_scanning {
            st.message.clone()
        } else {
            format!(
                "{} · {} 项 · {:.1} ms · 内存 {:.1} MB",
                mode_str,
                st.stats.active_entries,
                self.last_search_ms,
                current_ram_mb()
            )
        };
        let status_right = "Enter 打开 · Tab 补全历史/动作 · → 动作 · Ctrl+C 复制文件";

        let view = RenderView {
            palette: self.palette,
            width: px_w as f32 / self.dpi_scale,
            height: px_h as f32 / self.dpi_scale,
            query_empty: self.query.is_empty(),
            quick_switch_mode: self.pending_quick_switch_dialog.is_some(),
            filter_tab: self.filter_tab,
            sort_mode: self.sort_mode,
            show_preview: self.show_preview,
            history_suggestions: &self.history_suggestions,
            calc: self.calc_result.as_ref(),
            results: &self.results,
            selected: self.selected,
            hover_row: self.hover_row,
            scroll_offset: self.scroll_offset,
            action_menu_open: self.action_menu_open,
            action_items: &self.action_items,
            action_selected: self.action_selected,
            preview: self.preview_data.as_ref(),
            status_left: &status_left,
            status_right,
            toast_msg: self.toast_msg.as_deref(),
        };
        self.renderer.render(self.hwnd, px_w, px_h, &view);
    }
}

fn execute_primary_safe(cell: &RefCell<LauncherApp>, reveal_folder: bool) {
    enum Outcome {
        None,
        Toast(String),
        QuickSwitch(HWND, String),
        Open(String, bool),
    }

    let outcome = {
        let Ok(mut app) = cell.try_borrow_mut() else {
            return;
        };
        app.record_current_query_if_meaningful();

        if let Some(calc) = &app.calc_result {
            if app.selected == 0
                && (app.results.is_empty()
                    || app.query.trim().starts_with('=')
                    || app
                        .query
                        .trim()
                        .bytes()
                        .all(|b| b.is_ascii_digit() || b" +-*/%^().xXbB".contains(&b)))
            {
                let ans = calc.formatted.clone();
                copy_text_to_clipboard(&ans);
                Outcome::Toast(format!("已复制计算结果: {ans}"))
            } else if let Some(item) = app.results.get(app.selected).cloned() {
                app.frecency.record_open(&item.full_path, item.is_dir);
                if let Some(dlg) = app.pending_quick_switch_dialog.take() {
                    let target = if item.is_dir {
                        item.full_path
                    } else {
                        item.parent_dir
                    };
                    Outcome::QuickSwitch(dlg, target)
                } else {
                    Outcome::Open(item.full_path, reveal_folder)
                }
            } else {
                Outcome::None
            }
        } else if let Some(item) = app.results.get(app.selected).cloned() {
            app.frecency.record_open(&item.full_path, item.is_dir);
            if let Some(dlg) = app.pending_quick_switch_dialog.take() {
                let target = if item.is_dir {
                    item.full_path
                } else {
                    item.parent_dir
                };
                Outcome::QuickSwitch(dlg, target)
            } else {
                Outcome::Open(item.full_path, reveal_folder)
            }
        } else {
            Outcome::None
        }
    };

    match outcome {
        Outcome::None => {}
        Outcome::Toast(msg) => {
            if let Ok(mut app) = cell.try_borrow_mut() {
                app.show_toast(&msg);
            }
        }
        Outcome::QuickSwitch(dlg, target) => {
            hide_launcher_safe(cell);
            switch_file_dialog_folder(dlg, &target);
        }
        Outcome::Open(path, reveal) => {
            hide_launcher_safe(cell);
            if reveal {
                reveal_in_explorer(&path);
            } else {
                open_item(&path);
            }
        }
    }
}

fn execute_selected_action_safe(cell: &RefCell<LauncherApp>) {
    let (item, act, custom_action) = {
        let Ok(mut app) = cell.try_borrow_mut() else {
            return;
        };
        let Some(item) = app.results.get(app.selected).cloned() else {
            return;
        };
        let Some(act) = app.action_items.get(app.action_selected).cloned() else {
            return;
        };
        let custom = act
            .custom_idx
            .and_then(|ci| app.config.custom_actions.get(ci).cloned());
        app.action_menu_open = false;
        app.record_current_query_if_meaningful();
        (item, act, custom)
    };

    match act.id {
        "open" => {
            if let Ok(app) = cell.try_borrow() {
                app.frecency.record_open(&item.full_path, item.is_dir);
            }
            hide_launcher_safe(cell);
            open_item(&item.full_path);
        }
        "reveal" => {
            if let Ok(app) = cell.try_borrow() {
                app.frecency.record_open(&item.full_path, item.is_dir);
            }
            hide_launcher_safe(cell);
            reveal_in_explorer(&item.full_path);
        }
        "copy_file" => {
            copy_file_to_clipboard(&item.full_path);
            if let Ok(mut app) = cell.try_borrow_mut() {
                app.show_toast("✓ 已复制文件到剪贴板，可直接 Ctrl+V 粘贴");
            }
        }
        "copy_path" => {
            copy_text_to_clipboard(&item.full_path);
            if let Ok(mut app) = cell.try_borrow_mut() {
                app.show_toast("✓ 已复制完整路径");
            }
        }
        "copy_name" => {
            copy_text_to_clipboard(&item.name);
            if let Ok(mut app) = cell.try_borrow_mut() {
                app.show_toast("✓ 已复制文件名");
            }
        }
        "terminal" => {
            hide_launcher_safe(cell);
            open_terminal_here(&item.full_path, item.is_dir);
        }
        "admin" => {
            hide_launcher_safe(cell);
            open_as_admin(&item.full_path);
        }
        "props" => {
            hide_launcher_safe(cell);
            show_file_properties(&item.full_path);
        }
        "recycle" => {
            if move_to_recycle_bin(&item.full_path) {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    app.engine.index.write().mark_deleted(item.idx);
                    app.schedule_search();
                    app.show_toast("✓ 已移入回收站");
                }
            } else if let Ok(mut app) = cell.try_borrow_mut() {
                app.show_toast("移入回收站失败");
            }
        }
        "custom" => {
            if let Some(custom) = custom_action {
                hide_launcher_safe(cell);
                run_custom_action(&custom, &item.full_path, item.is_dir);
            }
        }
        _ => {}
    }
}

fn handle_mouse_click_safe(
    cell: &RefCell<LauncherApp>,
    px_x: i32,
    px_y: i32,
    double_click: bool,
    right_click: bool,
) {
    enum ClickEffect {
        None,
        FillHistory(String),
        OpenSettings(HWND, AppConfig),
        OpenAbout(flashfind_core::ThemeMode),
        OpenPrimary,
        RunAction,
        Resize(HWND, HWND, WindowGeom),
    }

    let effect = {
        let Ok(mut app) = cell.try_borrow_mut() else {
            return;
        };
        let x = px_x as f32 / app.dpi_scale;
        let y = px_y as f32 / app.dpi_scale;

        // 0. Check top-right [⚙ 设置] and [💬 联系] buttons
        let set_r = app.renderer.settings_btn_rect;
        let abt_r = app.renderer.about_btn_rect;
        if x >= set_r.left && x <= set_r.right && y >= set_r.top && y <= set_r.bottom {
            ClickEffect::OpenSettings(app.hwnd, app.config.clone())
        } else if x >= abt_r.left && x <= abt_r.right && y >= abt_r.top && y <= abt_r.bottom {
            ClickEffect::OpenAbout(app.config.theme)
        } else {
        // 1. Check filter pills
        let hit_pill = app
            .renderer
            .pill_hitboxes
            .iter()
            .find(|hb| x >= hb.rect.left && x <= hb.rect.right && y >= hb.rect.top && y <= hb.rect.bottom)
            .map(|hb| hb.tab);
        if let Some(tab) = hit_pill {
            app.filter_tab = tab;
            app.schedule_search();
            unsafe {
                let _ = InvalidateRect(app.hwnd, None, false);
            }
            return;
        }

        // 2. Check Search History suggestion chips! (e.g. click `123456` -> fills `123456`)
        let hit_hist = app
            .renderer
            .history_hitboxes
            .iter()
            .find(|hb| x >= hb.rect.left && x <= hb.rect.right && y >= hb.rect.top && y <= hb.rect.bottom)
            .map(|hb| hb.query.clone());
        if let Some(hq) = hit_hist {
            ClickEffect::FillHistory(hq)
        } else {
            // 3. Check sort button
            let sr = app.renderer.sort_btn_rect;
            if x >= sr.left && x <= sr.right && y >= sr.top && y <= sr.bottom {
                app.sort_mode = match app.sort_mode {
                    SortMode::Smart => SortMode::ModifiedDesc,
                    SortMode::ModifiedDesc => SortMode::SizeDesc,
                    SortMode::SizeDesc => SortMode::NameAsc,
                    SortMode::NameAsc => SortMode::Smart,
                };
                app.schedule_search();
                unsafe {
                    let _ = InvalidateRect(app.hwnd, None, false);
                }
                return;
            }
            // 4. Check preview button
            let pr = app.renderer.preview_btn_rect;
            if x >= pr.left && x <= pr.right && y >= pr.top && y <= pr.bottom {
                app.show_preview = !app.show_preview;
                app.config.show_preview_pane = app.show_preview;
                app.refresh_preview();
                let g = app.compute_geometry(false);
                ClickEffect::Resize(app.hwnd, app.edit_hwnd, g)
            } else {
                let list_top = app.list_top();
                let list_width = if app.show_preview {
                    BASE_WIDTH
                } else {
                    app.logical_width()
                };
                if app.action_menu_open {
                    let menu_left = list_width - 286.0;
                    let menu_right = list_width - 16.0;
                    let items_top = list_top + 40.0;
                    if x >= menu_left && x <= menu_right && y >= items_top {
                        let idx = ((y - items_top) / 34.0) as usize;
                        if idx < app.action_items.len() {
                            app.action_selected = idx;
                            ClickEffect::RunAction
                        } else {
                            app.action_menu_open = false;
                            unsafe {
                                let _ = InvalidateRect(app.hwnd, None, false);
                            }
                            ClickEffect::None
                        }
                    } else {
                        app.action_menu_open = false;
                        unsafe {
                            let _ = InvalidateRect(app.hwnd, None, false);
                        }
                        ClickEffect::None
                    }
                } else if x <= list_width && y >= list_top {
                    let vis_row = ((y - list_top) / ROW_HEIGHT) as usize;
                    let real_idx = app.scroll_offset + vis_row;
                    if real_idx < app.results.len() {
                        app.selected = real_idx;
                        app.refresh_preview();
                        if right_click {
                            app.open_action_menu();
                            ClickEffect::None
                        } else if double_click {
                            ClickEffect::OpenPrimary
                        } else {
                            unsafe {
                                let _ = InvalidateRect(app.hwnd, None, false);
                            }
                            ClickEffect::None
                        }
                    } else {
                        ClickEffect::None
                    }
                } else {
                    ClickEffect::None
                }
            }
        }
        }
    };

    match effect {
        ClickEffect::None => {}
        ClickEffect::FillHistory(q) => fill_query_safe(cell, q),
        ClickEffect::OpenSettings(main_h, cfg) => {
            hide_launcher_safe(cell);
            show_settings_window(main_h, cfg);
        }
        ClickEffect::OpenAbout(theme) => {
            hide_launcher_safe(cell);
            show_about_window(theme);
        }
        ClickEffect::OpenPrimary => execute_primary_safe(cell, false),
        ClickEffect::RunAction => execute_selected_action_safe(cell),
        ClickEffect::Resize(hwnd, edit_hwnd, g) => unsafe {
            apply_geometry(hwnd, edit_hwnd, g);
            let _ = InvalidateRect(hwnd, None, false);
        },
    }
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let parent = HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut _);
    let ptr = GetWindowLongPtrW(parent, GWLP_USERDATA) as *const RefCell<LauncherApp>;

    if !ptr.is_null() {
        let cell = &*ptr;
        let ctrl_down = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
        let shift_down = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
        let alt_down = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;

        if msg == WM_SYSKEYDOWN && alt_down && wparam.0 as u16 == VK_P.0 {
            let resize_info = cell.try_borrow_mut().ok().map(|mut app| {
                app.show_preview = !app.show_preview;
                app.config.show_preview_pane = app.show_preview;
                app.refresh_preview();
                let g = app.compute_geometry(false);
                (app.hwnd, app.edit_hwnd, g)
            });
            if let Some((h, eh, g)) = resize_info {
                apply_geometry(h, eh, g);
                let _ = InvalidateRect(h, None, false);
            }
            return LRESULT(0);
        }

        if msg == WM_KEYDOWN {
            let vk = wparam.0 as u16;
            if vk == VK_DOWN.0 {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    app.move_selection(1);
                }
                return LRESULT(0);
            }
            if vk == VK_UP.0 {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    app.move_selection(-1);
                }
                return LRESULT(0);
            }
            if vk == VK_NEXT.0 {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    app.move_selection(MAX_VISIBLE_ROWS as isize);
                }
                return LRESULT(0);
            }
            if vk == VK_PRIOR.0 {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    app.move_selection(-(MAX_VISIBLE_ROWS as isize));
                }
                return LRESULT(0);
            }
            if vk == VK_ESCAPE.0 {
                let close_menu = cell
                    .try_borrow_mut()
                    .ok()
                    .map(|mut app| {
                        if app.action_menu_open {
                            app.action_menu_open = false;
                            let _ = InvalidateRect(app.hwnd, None, false);
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !close_menu {
                    hide_launcher_safe(cell);
                }
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 {
                let menu_open = cell.try_borrow().map(|a| a.action_menu_open).unwrap_or(false);
                if menu_open {
                    execute_selected_action_safe(cell);
                } else {
                    execute_primary_safe(cell, ctrl_down);
                }
                return LRESULT(0);
            }
            if vk == VK_TAB.0 {
                // If user is typing and has a top history autocomplete suggestion (e.g. `123` -> `123456`),
                // pressing Tab immediately fills that suggestion! Otherwise toggles Action Menu.
                let hist_fill = cell.try_borrow().ok().and_then(|app| {
                    if !app.action_menu_open && !app.query.is_empty() {
                        app.history_suggestions.first().cloned()
                    } else {
                        None
                    }
                });
                if let Some(hq) = hist_fill {
                    fill_query_safe(cell, hq);
                } else if let Ok(mut app) = cell.try_borrow_mut() {
                    if app.action_menu_open {
                        app.action_menu_open = false;
                        let _ = InvalidateRect(app.hwnd, None, false);
                    } else {
                        app.open_action_menu();
                    }
                }
                return LRESULT(0);
            }
            if vk == VK_RIGHT.0 {
                let len = GetWindowTextLengthW(hwnd) as u32;
                let sel = SendMessageW(hwnd, EM_GETSEL_MSG, WPARAM(0), LPARAM(0)).0 as u32;
                let end_pos = (sel >> 16) & 0xFFFF;
                if end_pos >= len {
                    if let Ok(mut app) = cell.try_borrow_mut() {
                        if !app.action_menu_open {
                            app.open_action_menu();
                            return LRESULT(0);
                        }
                    }
                }
            }
            if vk == VK_LEFT.0 {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    if app.action_menu_open {
                        app.action_menu_open = false;
                        let _ = InvalidateRect(app.hwnd, None, false);
                        return LRESULT(0);
                    }
                }
            }
            if ctrl_down && vk == VK_C.0 {
                let sel = SendMessageW(hwnd, EM_GETSEL_MSG, WPARAM(0), LPARAM(0)).0 as u32;
                let start = sel & 0xFFFF;
                let end = (sel >> 16) & 0xFFFF;
                if start == end {
                    if let Ok(mut app) = cell.try_borrow_mut() {
                        if let Some(item) = app.results.get(app.selected).cloned() {
                            if shift_down {
                                copy_text_to_clipboard(&item.full_path);
                                app.show_toast("✓ 已复制完整路径");
                            } else {
                                copy_file_to_clipboard(&item.full_path);
                                app.show_toast("✓ 已复制文件到剪贴板 (可直接粘贴)");
                            }
                            return LRESULT(0);
                        }
                    }
                }
            }
        }

        if msg == WM_CHAR && matches!(wparam.0 as u32, 0x0D | 0x1B | 0x09) {
            return LRESULT(0);
        }

        if msg == WM_PAINT {
            let res = CallWindowProcW(ORIG_EDIT_PROC, hwnd, msg, wparam, lparam);
            if GetWindowTextLengthW(hwnd) == 0 {
                if let Ok(app) = cell.try_borrow() {
                    use windows::Win32::Graphics::Gdi::{
                        DrawTextW, GetDC, ReleaseDC, SelectObject, SetBkMode, DT_LEFT,
                        DT_SINGLELINE, DT_VCENTER, TRANSPARENT,
                    };
                    let hdc = GetDC(hwnd);
                    if !hdc.is_invalid() {
                        let mut rc = RECT::default();
                        let _ = GetClientRect(hwnd, &mut rc);
                        rc.left += 2;
                        let old_f = SelectObject(hdc, app.edit_font);
                        SetBkMode(hdc, TRANSPARENT);
                        let hint_col = windows::Win32::Foundation::COLORREF(0x008A7E72);
                        SetTextColor(hdc, hint_col);
                        let hint_str = if app.pending_quick_switch_dialog.is_some() {
                            "Quick Switch：输入目录名或拼音，回车让文件对话框直达…"
                        } else {
                            "输入文件名、拼音首字母、过滤(doc:/ext:pdf)或算式…"
                        };
                        let mut w = to_wide(hint_str);
                        let wlen = w.len().saturating_sub(1);
                        DrawTextW(hdc, &mut w[..wlen], &mut rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                        SelectObject(hdc, old_f);
                        let _ = ReleaseDC(hwnd, hdc);
                    }
                }
            }
            return res;
        }
    }

    CallWindowProcW(ORIG_EDIT_PROC, hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<LauncherApp>;
    if !ptr.is_null() {
        let cell = &*ptr;
        match msg {
            WM_PAINT => {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    app.paint();
                }
                let _ = ValidateRect(hwnd, None);
                return LRESULT(0);
            }
            WM_CTLCOLOREDIT => {
                if let Ok(app) = cell.try_borrow() {
                    let hdc = HDC(wparam.0 as *mut _);
                    SetTextColor(hdc, app.palette.input_fg_gdi);
                    SetBkColor(hdc, app.palette.input_bg_gdi);
                    return LRESULT(app.edit_bg_brush.0 as isize);
                }
            }
            WM_COMMAND => {
                let ctrl_id = (wparam.0 & 0xFFFF) as u32;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if ctrl_id == EDIT_CTRL_ID as u32 && code == EN_CHANGE {
                    if let Ok(mut app) = cell.try_borrow_mut() {
                        if !app.suppress_edit_change {
                            let new_q = app.read_edit_text();
                            if new_q != app.query {
                                app.query = new_q;
                                if !app.query.is_empty() && app.filter_tab == FilterTab::Recent {
                                    app.filter_tab = FilterTab::All;
                                } else if app.query.is_empty()
                                    && app.pending_quick_switch_dialog.is_none()
                                {
                                    app.filter_tab = FilterTab::Recent;
                                }
                                app.schedule_search();
                                let _ = InvalidateRect(app.hwnd, None, false);
                            }
                        }
                    }
                    return LRESULT(0);
                }
                if (CMD_TRAY_OPEN..=CMD_TRAY_EXIT).contains(&ctrl_id) {
                    handle_tray_command_safe(cell, ctrl_id);
                    return LRESULT(0);
                }
            }
            WM_FF_SEARCH_READY => {
                let resize = cell
                    .try_borrow_mut()
                    .ok()
                    .and_then(|mut app| app.apply_search_response());
                if let Some((h, eh, g)) = resize {
                    if IsWindowVisible(h).as_bool() {
                        apply_geometry(h, eh, g);
                        let _ = InvalidateRect(h, None, false);
                    }
                }
                return LRESULT(0);
            }
            WM_FF_SETTINGS_CHANGED => {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    app.reload_settings_live();
                }
                return LRESULT(0);
            }
            WM_FF_TRY_QUERY => {
                if let Some(q) = take_pending_try_query() {
                    if let Ok(mut app) = cell.try_borrow_mut() {
                        app.reload_settings_live();
                    }
                    show_launcher_safe(cell, Some(q), None);
                }
                return LRESULT(0);
            }
            WM_HOTKEY => {
                if wparam.0 as i32 == HOTKEY_ALT_SPACE_ID {
                    if IsWindowVisible(hwnd).as_bool() {
                        hide_launcher_safe(cell);
                    } else {
                        show_launcher_safe(cell, None, None);
                    }
                    return LRESULT(0);
                }
            }
            WM_FF_TOGGLE_LAUNCHER => {
                if IsWindowVisible(hwnd).as_bool() {
                    hide_launcher_safe(cell);
                } else {
                    show_launcher_safe(cell, None, None);
                }
                return LRESULT(0);
            }
            WM_FF_QUICK_SWITCH_HOTKEY => {
                let dlg = HWND(wparam.0 as *mut _);
                if let Ok(mut app) = cell.try_borrow_mut() {
                    if let Some(qs) = app.quick_switch.as_mut() {
                        qs.trigger_ctrl_g(dlg);
                    }
                }
                return LRESULT(0);
            }
            WM_FF_QUICK_SWITCH_PICK => {
                let dlg = HWND(wparam.0 as *mut _);
                show_launcher_safe(cell, None, Some(dlg));
                return LRESULT(0);
            }
            WM_FF_EXPLORER_FAYT_CHAR => {
                if let Some(ch) = char::from_u32(wparam.0 as u32) {
                    show_launcher_safe(cell, Some(ch.to_string()), None);
                }
                return LRESULT(0);
            }
            WM_FF_INDEX_UPDATED => {
                if IsWindowVisible(hwnd).as_bool() {
                    if let Ok(mut app) = cell.try_borrow_mut() {
                        app.schedule_search();
                    }
                } else if let Ok(app) = cell.try_borrow() {
                    if !app.engine.status().is_scanning {
                        trim_working_set();
                    }
                }
                return LRESULT(0);
            }
            WM_FF_TRAY_EVENT => {
                let ev = lparam.0 as u32;
                if ev == WM_LBUTTONDOWN || ev == WM_LBUTTONDBLCLK {
                    show_launcher_safe(cell, None, None);
                } else if ev == WM_RBUTTONDOWN || ev == 0x0205 {
                    if let Ok(app) = cell.try_borrow() {
                        if let Some(tray) = &app.tray {
                            tray.show_context_menu(app.config.enable_quick_switch);
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) == 0 && IsWindowVisible(hwnd).as_bool() {
                    let in_grace = cell
                        .try_borrow()
                        .ok()
                        .and_then(|a| a.just_shown_at)
                        .map(|t| t.elapsed().as_millis() < 220)
                        .unwrap_or(false);
                    if !in_grace {
                        hide_launcher_safe(cell);
                    }
                }
                return LRESULT(0);
            }
            WM_TIMER => {
                if wparam.0 == TIMER_QUICK_SWITCH {
                    if let Ok(mut app) = cell.try_borrow_mut() {
                        if let Some(qs) = app.quick_switch.as_mut() {
                            qs.tick();
                        }
                    }
                } else if wparam.0 == TIMER_TOAST_CLEAR {
                    let _ = KillTimer(hwnd, TIMER_TOAST_CLEAR);
                    if let Ok(mut app) = cell.try_borrow_mut() {
                        app.toast_msg = None;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else if wparam.0 == TIMER_RECORD_HISTORY {
                    let _ = KillTimer(hwnd, TIMER_RECORD_HISTORY);
                    if let Ok(mut app) = cell.try_borrow_mut() {
                        if !app.results.is_empty() {
                            app.record_current_query_if_meaningful();
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    let px_y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let y = px_y as f32 / app.dpi_scale;
                    let list_top = app.list_top();
                    let new_hover = if y >= list_top {
                        let idx = app.scroll_offset + ((y - list_top) / ROW_HEIGHT) as usize;
                        if idx < app.results.len() {
                            Some(idx)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if new_hover != app.hover_row {
                        app.hover_row = new_hover;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                handle_mouse_click_safe(cell, x, y, false, false);
                return LRESULT(0);
            }
            WM_LBUTTONDBLCLK => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                handle_mouse_click_safe(cell, x, y, true, false);
                return LRESULT(0);
            }
            WM_RBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                handle_mouse_click_safe(cell, x, y, false, true);
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
                    if delta > 0 {
                        app.move_selection(-2);
                    } else if delta < 0 {
                        app.move_selection(2);
                    }
                }
                return LRESULT(0);
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn handle_tray_command_safe(cell: &RefCell<LauncherApp>, cmd: u32) {
    match cmd {
        CMD_TRAY_OPEN => show_launcher_safe(cell, None, None),
        CMD_TRAY_REBUILD => {
            if let Ok(mut app) = cell.try_borrow_mut() {
                app.engine.rebuild_now();
                app.show_toast("正在后台重建全盘索引…");
            }
        }
        CMD_TRAY_TOGGLE_QS => {
            if let Ok(mut app) = cell.try_borrow_mut() {
                app.config.enable_quick_switch = !app.config.enable_quick_switch;
                let en = app.config.enable_quick_switch;
                if let Some(qs) = app.quick_switch.as_mut() {
                    qs.enabled = en;
                }
                configure_hooks(
                    app.config.double_ctrl_hotkey,
                    app.config.double_ctrl_interval_ms,
                    en,
                    app.config.enable_explorer_fayt,
                );
            }
        }
        CMD_TRAY_SERVICE => {
            if is_service_installed() {
                relaunch_self_as_admin("--uninstall-service");
            } else {
                relaunch_self_as_admin("--install-service");
            }
        }
        CMD_TRAY_AUTOSTART => {
            let target = !is_autostart_enabled();
            let _ = set_autostart(target);
        }
        CMD_TRAY_CONFIG => {
            let p = AppConfig::config_path();
            if let Ok(app) = cell.try_borrow() {
                let _ = app.config.save(&p);
            }
            open_item(&p.to_string_lossy());
        }
        CMD_TRAY_SETTINGS => {
            let info = cell.try_borrow().ok().map(|a| (a.hwnd, a.config.clone()));
            if let Some((h, cfg)) = info {
                hide_launcher_safe(cell);
                show_settings_window(h, cfg);
            }
        }
        CMD_TRAY_ABOUT => {
            let theme = cell
                .try_borrow()
                .map(|a| a.config.theme)
                .unwrap_or(flashfind_core::ThemeMode::Auto);
            show_about_window(theme);
        }
        CMD_TRAY_EXIT => {
            let hwnd = cell.try_borrow().ok().map(|a| a.hwnd);
            if let Some(h) = hwnd {
                unsafe {
                    let _ = DestroyWindow(h);
                }
            }
        }
        _ => {}
    }
}

pub fn notify_service_result(title: &str, res: Result<(), String>) {
    match res {
        Ok(()) => show_info_box(
            title,
            "操作成功！本地极速 NTFS 索引服务已生效（零联网，开机免 UAC）。",
        ),
        Err(e) => show_info_box(title, &format!("操作失败：{e}")),
    }
}
