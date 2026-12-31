//! Native Win32 + Direct2D Settings & Advanced Search Syntax Guide Window.
//! Includes:
//! - Live Theme Switcher (Auto / Dark / Light) with instant hot-reload
//! - Auto-Start on Windows Boot toggle
//! - Advanced Search Syntax toggle + interactive click-to-try cheat sheet
//! - Quick Switch & Local NTFS Service controls

use crate::hooks::hotkey::{WM_FF_SETTINGS_CHANGED, WM_FF_TRY_QUERY};
use crate::shell_ops::relaunch_self_as_admin;
use crate::ui::tray::load_app_icon;
use crate::util::{is_autostart_enabled, set_autostart, should_use_dark_mode, to_wide};
use flashfind_core::{AppConfig, ThemeMode};
use flashfind_indexer::service::is_service_installed;
use parking_lot::Mutex;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{InvalidateRect, ValidateRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetSystemMetrics,
    GetWindowLongPtrW, IsWindow, PostMessageW, RegisterClassW, SetForegroundWindow,
    SetWindowLongPtrW, ShowWindow, GWLP_USERDATA, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, WM_DESTROY,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WNDCLASSW, WS_CAPTION, WS_EX_TOPMOST, WS_OVERLAPPED,
    WS_SYSMENU,
};

const SETTINGS_CLASS: &str = "FlashFindSettingsWindow";
const WIN_W: i32 = 680;
const WIN_H: i32 = 620;

static PENDING_TRY_QUERY: Mutex<Option<String>> = Mutex::new(None);
static mut SETTINGS_HWND_SINGLETON: HWND = HWND(std::ptr::null_mut());

pub fn take_pending_try_query() -> Option<String> {
    PENDING_TRY_QUERY.lock().take()
}

struct SyntaxTip {
    tag: &'static str,
    example: &'static str,
    desc: &'static str,
}

const SYNTAX_TIPS: &[SyntaxTip] = &[
    SyntaxTip {
        tag: "或逻辑 |",
        example: "pdf | docx",
        desc: "空格=同时包含(AND)，| 或 OR=匹配任一条件",
    },
    SyntaxTip {
        tag: "精确短语 \"\"",
        example: "\"FlashFind\"",
        desc: "双引号内连续精确匹配，含空格词不被拆分",
    },
    SyntaxTip {
        tag: "通配符 * ?",
        example: "2026*.pdf",
        desc: "* 匹配任意多字符，? 匹配单个字符",
    },
    SyntaxTip {
        tag: "正则表达式",
        example: "regex:^.*\\.(png|jpg)$",
        desc: "regex: 或 re: 完整正则搜索（Listary Pro 级能力全免费）",
    },
    SyntaxTip {
        tag: "类型 / 扩展名",
        example: "ext:pdf;docx",
        desc: "支持 ext: / doc: / img: / vid: / zip: / folder: / app:",
    },
    SyntaxTip {
        tag: "修改时间 dm:",
        example: "dm:7d",
        desc: "dm:today / yesterday / 7d / 2026-12 / >2026-12-01",
    },
    SyntaxTip {
        tag: "大小筛选 size:",
        example: "size:1mb..50mb",
        desc: "size:>10mb / size:<500kb / size:1mb..50mb / size:empty",
    },
    SyntaxTip {
        tag: "路径 / 精确 / 排除",
        example: "path:desktop !tmp",
        desc: "path:限定目录，exact:精确全名，!关键词 排除干扰项",
    },
];

struct SettingsState {
    hwnd: HWND,
    main_hwnd: HWND,
    config: AppConfig,
    autostart_on: bool,
    service_installed: bool,
    factory: ID2D1Factory,
    rt: Option<ID2D1HwndRenderTarget>,
    fmt_title: IDWriteTextFormat,
    fmt_section: IDWriteTextFormat,
    fmt_btn: IDWriteTextFormat,
    fmt_body: IDWriteTextFormat,
    fmt_code: IDWriteTextFormat,
    fmt_muted: IDWriteTextFormat,
    hover_example: Option<usize>,

    // Hitboxes
    theme_auto_rect: D2D_RECT_F,
    theme_dark_rect: D2D_RECT_F,
    theme_light_rect: D2D_RECT_F,
    autostart_rect: D2D_RECT_F,
    syntax_rect: D2D_RECT_F,
    quick_switch_rect: D2D_RECT_F,
    service_rect: D2D_RECT_F,
    example_rects: Vec<D2D_RECT_F>,
}

pub fn show_settings_window(main_hwnd: HWND, config: AppConfig) {
    unsafe {
        if !SETTINGS_HWND_SINGLETON.0.is_null() && IsWindow(SETTINGS_HWND_SINGLETON).as_bool() {
            let _ = ShowWindow(SETTINGS_HWND_SINGLETON, SW_SHOW);
            let _ = SetForegroundWindow(SETTINGS_HWND_SINGLETON);
            return;
        }

        let Ok(factory): Result<ID2D1Factory, _> =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
        else {
            return;
        };
        let Ok(dwrite): Result<IDWriteFactory, _> = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
        else {
            return;
        };

        let Ok(fmt_title) = make_fmt(&dwrite, "Microsoft YaHei UI", 18.0, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING) else { return };
        let Ok(fmt_section) = make_fmt(&dwrite, "Microsoft YaHei UI", 13.5, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING) else { return };
        let Ok(fmt_btn) = make_fmt(&dwrite, "Microsoft YaHei UI", 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER) else { return };
        let Ok(fmt_body) = make_fmt(&dwrite, "Microsoft YaHei UI", 12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING) else { return };
        let Ok(fmt_code) = make_fmt(&dwrite, "Consolas", 12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER) else { return };
        let Ok(fmt_muted) = make_fmt(&dwrite, "Microsoft YaHei UI", 11.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING) else { return };

        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cls = to_wide(SETTINGS_CLASS);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(settings_wnd_proc),
            hInstance: hinst.into(),
            hIcon: load_app_icon(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        let x = ((sw - WIN_W) / 2).max(40);
        let y = ((sh - WIN_H) / 2).max(30);

        let title = to_wide("闪搜 FlashFind · 设置与高级语法教学");
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST,
            PCWSTR(cls.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            WIN_W,
            WIN_H,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        apply_window_chrome(hwnd, should_use_dark_mode(config.theme));

        let state = Box::new(SettingsState {
            hwnd,
            main_hwnd,
            config,
            autostart_on: is_autostart_enabled(),
            service_installed: is_service_installed(),
            factory,
            rt: None,
            fmt_title,
            fmt_section,
            fmt_btn,
            fmt_body,
            fmt_code,
            fmt_muted,
            hover_example: None,
            theme_auto_rect: D2D_RECT_F::default(),
            theme_dark_rect: D2D_RECT_F::default(),
            theme_light_rect: D2D_RECT_F::default(),
            autostart_rect: D2D_RECT_F::default(),
            syntax_rect: D2D_RECT_F::default(),
            quick_switch_rect: D2D_RECT_F::default(),
            service_rect: D2D_RECT_F::default(),
            example_rects: Vec::new(),
        });

        let ptr = Box::into_raw(state);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        SETTINGS_HWND_SINGLETON = hwnd;

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(hwnd, None, false);
    }
}

unsafe fn apply_window_chrome(hwnd: HWND, dark: bool) {
    let round = DWMWCP_ROUND;
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        &round as *const _ as *const _,
        std::mem::size_of_val(&round) as u32,
    );
    let dark_val: i32 = if dark { 1 } else { 0 };
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        &dark_val as *const _ as *const _,
        std::mem::size_of_val(&dark_val) as u32,
    );
}

#[inline]
const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

impl SettingsState {
    fn save_and_notify(&self) {
        let _ = self.config.save(&AppConfig::config_path());
        unsafe {
            apply_window_chrome(self.hwnd, should_use_dark_mode(self.config.theme));
            let _ = PostMessageW(self.main_hwnd, WM_FF_SETTINGS_CHANGED, WPARAM(0), LPARAM(0));
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    fn paint(&mut self) {
        let dark = should_use_dark_mode(self.config.theme);
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            let px_w = (rc.right - rc.left).max(1) as u32;
            let px_h = (rc.bottom - rc.top).max(1) as u32;
            let w = px_w as f32;
            let h = px_h as f32;

            if self.rt.is_none() {
                let props = D2D1_RENDER_TARGET_PROPERTIES::default();
                let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: self.hwnd,
                    pixelSize: D2D_SIZE_U { width: px_w, height: px_h },
                    ..Default::default()
                };
                if let Ok(rt) = self.factory.CreateHwndRenderTarget(&props, &hprops) {
                    self.rt = Some(rt);
                }
            }
            let Some(rt) = self.rt.as_ref() else {
                return;
            };
            let _ = rt.Resize(&D2D_SIZE_U { width: px_w, height: px_h });

            let bg = if dark { rgba(22, 26, 34, 1.0) } else { rgba(247, 249, 253, 1.0) };
            let card = if dark { rgba(32, 37, 48, 1.0) } else { rgba(255, 255, 255, 1.0) };
            let pill = if dark { rgba(44, 51, 66, 1.0) } else { rgba(232, 237, 246, 1.0) };
            let fg = if dark { rgba(242, 245, 250, 1.0) } else { rgba(22, 28, 40, 1.0) };
            let muted = if dark { rgba(154, 165, 184, 1.0) } else { rgba(96, 108, 128, 1.0) };
            let accent = if dark { rgba(64, 136, 248, 1.0) } else { rgba(37, 99, 235, 1.0) };
            let accent_soft = if dark { rgba(64, 136, 248, 0.20) } else { rgba(37, 99, 235, 0.12) };
            let green = if dark { rgba(16, 185, 129, 1.0) } else { rgba(5, 150, 105, 1.0) };
            let divider = if dark { rgba(255, 255, 255, 0.08) } else { rgba(15, 23, 42, 0.09) };
            let white = rgba(255, 255, 255, 1.0);

            rt.BeginDraw();
            rt.Clear(Some(&bg));

            let Ok(card_br) = rt.CreateSolidColorBrush(&card, None) else { let _ = rt.EndDraw(None, None); return; };
            let Ok(pill_br) = rt.CreateSolidColorBrush(&pill, None) else { let _ = rt.EndDraw(None, None); return; };
            let Ok(fg_br) = rt.CreateSolidColorBrush(&fg, None) else { let _ = rt.EndDraw(None, None); return; };
            let Ok(muted_br) = rt.CreateSolidColorBrush(&muted, None) else { let _ = rt.EndDraw(None, None); return; };
            let Ok(accent_br) = rt.CreateSolidColorBrush(&accent, None) else { let _ = rt.EndDraw(None, None); return; };
            let Ok(soft_br) = rt.CreateSolidColorBrush(&accent_soft, None) else { let _ = rt.EndDraw(None, None); return; };
            let Ok(green_br) = rt.CreateSolidColorBrush(&green, None) else { let _ = rt.EndDraw(None, None); return; };
            let Ok(div_br) = rt.CreateSolidColorBrush(&divider, None) else { let _ = rt.EndDraw(None, None); return; };
            let Ok(white_br) = rt.CreateSolidColorBrush(&white, None) else { let _ = rt.EndDraw(None, None); return; };

            let pad = 20.0;

            // Header
            draw_txt(rt, "⚙ 闪搜设置 · 外观、自启与高级搜索语法", &self.fmt_title, D2D_RECT_F { left: pad, top: 14.0, right: w - pad, bottom: 44.0 }, &fg_br);

            // Section 1: Theme Switcher Row
            let theme_y = 54.0;
            let theme_card = D2D_RECT_F { left: pad, top: theme_y, right: w - pad, bottom: theme_y + 52.0 };
            rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: theme_card, radiusX: 10.0, radiusY: 10.0 }, &card_br);
            draw_txt(rt, "🎨 外观主题（实时切换）", &self.fmt_section, D2D_RECT_F { left: pad + 14.0, top: theme_y, right: pad + 210.0, bottom: theme_y + 52.0 }, &fg_br);

            let seg_w = 108.0;
            let seg_h = 32.0;
            let seg_y = theme_y + 10.0;
            let seg_start = w - pad - 14.0 - seg_w * 3.0 - 16.0;
            self.theme_auto_rect = D2D_RECT_F { left: seg_start, top: seg_y, right: seg_start + seg_w, bottom: seg_y + seg_h };
            self.theme_dark_rect = D2D_RECT_F { left: seg_start + seg_w + 8.0, top: seg_y, right: seg_start + seg_w * 2.0 + 8.0, bottom: seg_y + seg_h };
            self.theme_light_rect = D2D_RECT_F { left: seg_start + seg_w * 2.0 + 16.0, top: seg_y, right: seg_start + seg_w * 3.0 + 16.0, bottom: seg_y + seg_h };

            for (mode, rect, label) in [
                (ThemeMode::Auto, self.theme_auto_rect, "跟随系统"),
                (ThemeMode::Dark, self.theme_dark_rect, "🌙 暗色主题"),
                (ThemeMode::Light, self.theme_light_rect, "☀ 亮色主题"),
            ] {
                let active = self.config.theme == mode;
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect, radiusX: 8.0, radiusY: 8.0 },
                    if active { &accent_br } else { &pill_br },
                );
                draw_txt(rt, label, &self.fmt_btn, rect, if active { &white_br } else { &fg_br });
            }

            // Section 2: 2x2 Feature Switches Grid (Auto-Start, Advanced Syntax, Quick Switch, NTFS Service)
            let grid_y = theme_y + 62.0;
            let gap = 10.0;
            let cell_w = (w - pad * 2.0 - gap) * 0.5;
            let cell_h = 46.0;

            self.autostart_rect = D2D_RECT_F { left: pad, top: grid_y, right: pad + cell_w, bottom: grid_y + cell_h };
            self.syntax_rect = D2D_RECT_F { left: pad + cell_w + gap, top: grid_y, right: w - pad, bottom: grid_y + cell_h };
            self.quick_switch_rect = D2D_RECT_F { left: pad, top: grid_y + cell_h + gap, right: pad + cell_w, bottom: grid_y + cell_h * 2.0 + gap };
            self.service_rect = D2D_RECT_F { left: pad + cell_w + gap, top: grid_y + cell_h + gap, right: w - pad, bottom: grid_y + cell_h * 2.0 + gap };

            let toggle_cards = [
                (self.autostart_rect, "🚀 开机静默自启动", self.autostart_on, if self.autostart_on { "已开启" } else { "未开启" }),
                (self.syntax_rect, "🧠 高级搜索语法", self.config.enable_advanced_syntax, if self.config.enable_advanced_syntax { "已开启" } else { "纯文本" }),
                (self.quick_switch_rect, "📂 Quick Switch (Ctrl+G)", self.config.enable_quick_switch, if self.config.enable_quick_switch { "已开启" } else { "已关闭" }),
                (self.service_rect, "⚡ NTFS 免 UAC 服务", self.service_installed, if self.service_installed { "已安装" } else { "去安装" }),
            ];
            for (rect, label, on, badge) in toggle_cards {
                rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: 10.0, radiusY: 10.0 }, &card_br);
                draw_txt(
                    rt,
                    label,
                    &self.fmt_body,
                    D2D_RECT_F { left: rect.left + 14.0, top: rect.top, right: rect.right - 82.0, bottom: rect.bottom },
                    &fg_br,
                );
                let br = D2D_RECT_F { left: rect.right - 74.0, top: rect.top + 10.0, right: rect.right - 12.0, bottom: rect.bottom - 10.0 };
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: br, radiusX: 8.0, radiusY: 8.0 },
                    if on { &green_br } else { &pill_br },
                );
                draw_txt(rt, badge, &self.fmt_btn, br, if on { &white_br } else { &muted_br });
            }

            // Section 3: Interactive Advanced Search Syntax Cheat Sheet
            let tut_top = grid_y + cell_h * 2.0 + gap + 14.0;
            let tut_card = D2D_RECT_F { left: pad, top: tut_top, right: w - pad, bottom: h - 16.0 };
            rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: tut_card, radiusX: 12.0, radiusY: 12.0 }, &card_br);

            draw_txt(
                rt,
                "📖 高级搜索语法教学（参考 Everything / Listary · 点击右侧示例直接试用）",
                &self.fmt_section,
                D2D_RECT_F { left: pad + 14.0, top: tut_top + 6.0, right: w - pad - 14.0, bottom: tut_top + 32.0 },
                &accent_br,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: pad + 12.0, y: tut_top + 34.0 },
                D2D_POINT_2F { x: w - pad - 12.0, y: tut_top + 34.0 },
                &div_br,
                1.0,
                None,
            );

            self.example_rects.clear();
            let row_h = ((tut_card.bottom - (tut_top + 40.0)) / SYNTAX_TIPS.len() as f32).clamp(32.0, 39.0);
            for (i, tip) in SYNTAX_TIPS.iter().enumerate() {
                let ry = tut_top + 38.0 + i as f32 * row_h;
                let tag_r = D2D_RECT_F { left: pad + 14.0, top: ry, right: pad + 126.0, bottom: ry + row_h - 2.0 };
                let desc_r = D2D_RECT_F { left: pad + 130.0, top: ry, right: w - pad - 178.0, bottom: ry + row_h - 2.0 };
                let ex_r = D2D_RECT_F { left: w - pad - 170.0, top: ry + 4.0, right: w - pad - 12.0, bottom: ry + row_h - 6.0 };
                self.example_rects.push(ex_r);

                draw_txt(rt, tip.tag, &self.fmt_body, tag_r, &fg_br);
                draw_txt(rt, tip.desc, &self.fmt_muted, desc_r, &muted_br);

                let hovered = self.hover_example == Some(i);
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: ex_r, radiusX: 7.0, radiusY: 7.0 },
                    if hovered { &accent_br } else { &soft_br },
                );
                draw_txt(rt, tip.example, &self.fmt_code, ex_r, if hovered { &white_br } else { &accent_br });
            }

            let _ = rt.EndDraw(None, None);
        }
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
    if !ptr.is_null() {
        let st = &mut *ptr;
        match msg {
            WM_PAINT => {
                st.paint();
                let _ = ValidateRect(hwnd, None);
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let nh = st.example_rects.iter().position(|r| hit(*r, x, y));
                if nh != st.hover_example {
                    st.hover_example = nh;
                    let _ = InvalidateRect(hwnd, None, false);
                }
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;

                if hit(st.theme_auto_rect, x, y) {
                    st.config.theme = ThemeMode::Auto;
                    st.save_and_notify();
                    return LRESULT(0);
                }
                if hit(st.theme_dark_rect, x, y) {
                    st.config.theme = ThemeMode::Dark;
                    st.save_and_notify();
                    return LRESULT(0);
                }
                if hit(st.theme_light_rect, x, y) {
                    st.config.theme = ThemeMode::Light;
                    st.save_and_notify();
                    return LRESULT(0);
                }
                if hit(st.autostart_rect, x, y) {
                    let target = !st.autostart_on;
                    if set_autostart(target) {
                        st.autostart_on = is_autostart_enabled();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }
                if hit(st.syntax_rect, x, y) {
                    st.config.enable_advanced_syntax = !st.config.enable_advanced_syntax;
                    st.save_and_notify();
                    return LRESULT(0);
                }
                if hit(st.quick_switch_rect, x, y) {
                    st.config.enable_quick_switch = !st.config.enable_quick_switch;
                    st.save_and_notify();
                    return LRESULT(0);
                }
                if hit(st.service_rect, x, y) {
                    if st.service_installed {
                        relaunch_self_as_admin("--uninstall-service");
                    } else {
                        relaunch_self_as_admin("--install-service");
                    }
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                }
                // Click any syntax example to immediately try it inside the main search box!
                if let Some(idx) = st.example_rects.iter().position(|r| hit(*r, x, y)) {
                    if !st.config.enable_advanced_syntax {
                        st.config.enable_advanced_syntax = true;
                        st.save_and_notify();
                    }
                    *PENDING_TRY_QUERY.lock() = Some(SYNTAX_TIPS[idx].example.to_string());
                    let main = st.main_hwnd;
                    let _ = DestroyWindow(hwnd);
                    let _ = PostMessageW(main, WM_FF_TRY_QUERY, WPARAM(0), LPARAM(0));
                    return LRESULT(0);
                }
            }
            WM_DESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                SETTINGS_HWND_SINGLETON = HWND(std::ptr::null_mut());
                drop(Box::from_raw(ptr));
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

#[inline]
fn hit(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

unsafe fn make_fmt(
    dw: &IDWriteFactory,
    font_name: &str,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat, String> {
    let f = to_wide(font_name);
    let loc = to_wide("zh-CN");
    let fmt = dw
        .CreateTextFormat(
            PCWSTR(f.as_ptr()),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            PCWSTR(loc.as_ptr()),
        )
        .map_err(|e| e.to_string())?;
    let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    let _ = fmt.SetTextAlignment(align);
    let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    Ok(fmt)
}

unsafe fn draw_txt(
    rt: &ID2D1HwndRenderTarget,
    text: &str,
    fmt: &IDWriteTextFormat,
    rect: D2D_RECT_F,
    br: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
) {
    let w: Vec<u16> = text.encode_utf16().collect();
    rt.DrawText(&w, fmt, &rect, br, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
}
