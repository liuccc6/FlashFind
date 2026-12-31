//! Listary's Signature Killer Feature — Quick Switch for Windows Open/Save File Dialogs!
//!
//! Automatically detects active Windows Open/Save dialogs (`#32770` + `IFileDialog`),
//! docks a sleek Quick Switch bar directly beneath the dialog listing open Explorer folders
//! + recently accessed folders + pinned favorites, and jumps the dialog to any target folder
//! on click or `Ctrl+G` while preserving any filename typed in "Save As"!

use crate::shell_ops::get_open_explorer_folders;
use crate::util::to_wide;
use flashfind_core::FrecencyStore;
use std::path::Path;
use std::sync::Arc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    InvalidateRect, RoundRect, SelectObject, SetBkMode, SetTextColor, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE,
    DT_VCENTER, FF_DONTCARE, FW_MEDIUM, FW_SEMIBOLD, HFONT, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, EnumChildWindows, GetClassNameW, GetDlgCtrlID,
    GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    IsWindow, IsWindowVisible, PostMessageW, RegisterClassW, SendMessageW,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, GWLP_USERDATA, HWND_TOPMOST, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SW_HIDE, WM_COMMAND, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_PAINT, WM_SETTEXT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const QS_CLASS: &str = "FlashFindQuickSwitchBar";
const BAR_HEIGHT: i32 = 38;

#[derive(Clone)]
struct QuickChip {
    label: String,
    full_path: String,
    rect: RECT,
    is_search_btn: bool,
}

pub struct QuickSwitchState {
    pub bar_hwnd: HWND,
    pub main_hwnd: HWND,
    pub active_dialog: HWND,
    pub dark_mode: bool,
    pub enabled: bool,
    chips: Vec<QuickChip>,
    hover_idx: Option<usize>,
    last_dialog_rect: RECT,
    frecency: Arc<FrecencyStore>,
    favorites: Vec<String>,
    font: HFONT,
    font_bold: HFONT,
}

impl QuickSwitchState {
    pub fn create(
        main_hwnd: HWND,
        frecency: Arc<FrecencyStore>,
        favorites: Vec<String>,
        dark_mode: bool,
        enabled: bool,
    ) -> Box<Self> {
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let cls = to_wide(QS_CLASS);
            let wc = WNDCLASSW {
                lpfnWndProc: Some(qs_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(cls.as_ptr()),
                ..Default::default()
            };
            RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(cls.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                600,
                BAR_HEIGHT,
                None,
                None,
                hinst,
                None,
            )
            .unwrap_or_default();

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

            let face = to_wide("Microsoft YaHei UI");
            let font = CreateFontW(
                -13,
                0,
                0,
                0,
                FW_MEDIUM.0 as i32,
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
            let font_bold = CreateFontW(
                -13,
                0,
                0,
                0,
                FW_SEMIBOLD.0 as i32,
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

            let mut state = Box::new(Self {
                bar_hwnd: hwnd,
                main_hwnd,
                active_dialog: HWND::default(),
                dark_mode,
                enabled,
                chips: Vec::new(),
                hover_idx: None,
                last_dialog_rect: RECT::default(),
                frecency,
                favorites,
                font,
                font_bold,
            });
            let ptr = &mut *state as *mut Self as isize;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            state
        }
    }

    /// Called on a lightweight 180ms UI timer to dock/reposition/hide the Quick Switch bar.
    pub fn tick(&mut self) {
        if !self.enabled || self.bar_hwnd.0.is_null() {
            return;
        }
        unsafe {
            let fg = GetForegroundWindow();
            if fg == self.bar_hwnd {
                return;
            }
            if is_real_file_dialog(fg) {
                let mut r = RECT::default();
                if GetWindowRect(fg, &mut r).is_ok() {
                    let is_new_dialog = fg != self.active_dialog;
                    let moved = r.left != self.last_dialog_rect.left
                        || r.bottom != self.last_dialog_rect.bottom
                        || r.right != self.last_dialog_rect.right;
                    self.active_dialog = fg;
                    self.last_dialog_rect = r;

                    if is_new_dialog {
                        self.rebuild_chips((r.right - r.left).max(420));
                    }
                    if is_new_dialog || moved || !IsWindowVisible(self.bar_hwnd).as_bool() {
                        let w = (r.right - r.left).max(420);
                        let _ = SetWindowPos(
                            self.bar_hwnd,
                            HWND_TOPMOST,
                            r.left,
                            r.bottom + 4,
                            w,
                            BAR_HEIGHT,
                            SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                        let _ = InvalidateRect(self.bar_hwnd, None, false);
                    }
                }
            } else if !self.active_dialog.0.is_null() {
                if !IsWindow(self.active_dialog).as_bool() || !IsWindowVisible(self.active_dialog).as_bool() || fg != self.main_hwnd {
                    let _ = ShowWindow(self.bar_hwnd, SW_HIDE);
                    if fg != self.main_hwnd {
                        self.active_dialog = HWND::default();
                    }
                }
            }
        }
    }

    /// Triggered by `Ctrl+G`: immediately jumps active dialog to the topmost open Explorer
    /// folder (or opens FlashFind folder picker if no Explorer window is open).
    pub fn trigger_ctrl_g(&mut self, dlg: HWND) {
        self.active_dialog = dlg;
        let open_folders = get_open_explorer_folders();
        if let Some(first) = open_folders.first() {
            switch_file_dialog_folder(dlg, first);
            return;
        }
        // Fallback: open FlashFind in Quick Switch target mode so user can pick any folder
        unsafe {
            let _ = PostMessageW(
                self.main_hwnd,
                crate::hooks::hotkey::WM_FF_QUICK_SWITCH_PICK,
                WPARAM(dlg.0 as usize),
                LPARAM(0),
            );
        }
    }

    fn rebuild_chips(&mut self, bar_width: i32) {
        self.chips.clear();
        let mut x = 10;

        // First chip: Quick Search button
        let search_w = 116;
        self.chips.push(QuickChip {
            label: "⚡ 闪搜目录".to_string(),
            full_path: String::new(),
            rect: RECT {
                left: x,
                top: 6,
                right: x + search_w,
                bottom: BAR_HEIGHT - 6,
            },
            is_search_btn: true,
        });
        x += search_w + 8;

        // Merge open Explorer folders -> favorites -> recent folders (deduped)
        let mut candidates: Vec<(String, String)> = Vec::new();
        for dir in get_open_explorer_folders() {
            let short = short_folder_label(&dir, "📂 ");
            candidates.push((short, dir));
        }
        for dir in &self.favorites {
            if !candidates.iter().any(|(_, p)| p.eq_ignore_ascii_case(dir)) && Path::new(dir).is_dir() {
                candidates.push((short_folder_label(dir, "★ "), dir.clone()));
            }
        }
        for dir in self.frecency.recent_folders() {
            if !candidates.iter().any(|(_, p)| p.eq_ignore_ascii_case(&dir)) && Path::new(&dir).is_dir() {
                candidates.push((short_folder_label(&dir, "🕒 "), dir));
            }
        }

        for (label, full_path) in candidates.into_iter().take(6) {
            let est_w = (label.chars().count() as i32 * 11 + 24).clamp(74, 155);
            if x + est_w > bar_width - 10 {
                break;
            }
            self.chips.push(QuickChip {
                label,
                full_path,
                rect: RECT {
                    left: x,
                    top: 6,
                    right: x + est_w,
                    bottom: BAR_HEIGHT - 6,
                },
                is_search_btn: false,
            });
            x += est_w + 6;
        }
    }

    fn paint(&self) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(self.bar_hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(self.bar_hwnd, &mut rc);

            let bg_col = if self.dark_mode { rgb(26, 30, 38) } else { rgb(245, 247, 252) };
            let chip_bg = if self.dark_mode { rgb(40, 46, 58) } else { rgb(230, 235, 245) };
            let chip_hover = if self.dark_mode { rgb(56, 82, 130) } else { rgb(206, 222, 250) };
            let accent_bg = rgb(52, 120, 246);
            let fg_col = if self.dark_mode { rgb(236, 240, 248) } else { rgb(28, 34, 46) };

            let bg_brush = CreateSolidBrush(bg_col);
            FillRect(hdc, &rc, bg_brush);
            let _ = DeleteObject(bg_brush);

            SetBkMode(hdc, TRANSPARENT);

            for (i, chip) in self.chips.iter().enumerate() {
                let hovered = self.hover_idx == Some(i);
                let fill = if chip.is_search_btn {
                    accent_bg
                } else if hovered {
                    chip_hover
                } else {
                    chip_bg
                };
                let br = CreateSolidBrush(fill);
                let old_br = SelectObject(hdc, br);
                let _ = RoundRect(
                    hdc,
                    chip.rect.left,
                    chip.rect.top,
                    chip.rect.right,
                    chip.rect.bottom,
                    10,
                    10,
                );
                SelectObject(hdc, old_br);
                let _ = DeleteObject(br);

                let old_font = SelectObject(
                    hdc,
                    if chip.is_search_btn { self.font_bold } else { self.font },
                );
                SetTextColor(
                    hdc,
                    if chip.is_search_btn { rgb(255, 255, 255) } else { fg_col },
                );
                let mut tr = RECT {
                    left: chip.rect.left + 8,
                    top: chip.rect.top,
                    right: chip.rect.right - 8,
                    bottom: chip.rect.bottom,
                };
                let mut w = to_wide(&chip.label);
                let wlen = w.len().saturating_sub(1);
                DrawTextW(
                    hdc,
                    &mut w[..wlen],
                    &mut tr,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                SelectObject(hdc, old_font);
            }

            let _ = EndPaint(self.bar_hwnd, &ps);
        }
    }
}

impl Drop for QuickSwitchState {
    fn drop(&mut self) {
        unsafe {
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font);
            }
            if !self.font_bold.is_invalid() {
                let _ = DeleteObject(self.font_bold);
            }
        }
    }
}

#[inline]
fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

fn short_folder_label(path: &str, prefix: &str) -> String {
    let name = Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(path);
    format!("{prefix}{name}")
}

unsafe extern "system" fn qs_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut QuickSwitchState;
    if !ptr.is_null() {
        let st = &mut *ptr;
        match msg {
            WM_PAINT => {
                st.paint();
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let new_hover = st.chips.iter().position(|c| {
                    x >= c.rect.left && x <= c.rect.right && y >= c.rect.top && y <= c.rect.bottom
                });
                if new_hover != st.hover_idx {
                    st.hover_idx = new_hover;
                    let _ = InvalidateRect(hwnd, None, false);
                }
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                if let Some(chip) = st.chips.iter().find(|c| {
                    x >= c.rect.left && x <= c.rect.right && y >= c.rect.top && y <= c.rect.bottom
                }) {
                    let dlg = st.active_dialog;
                    if chip.is_search_btn {
                        let _ = PostMessageW(
                            st.main_hwnd,
                            crate::hooks::hotkey::WM_FF_QUICK_SWITCH_PICK,
                            WPARAM(dlg.0 as usize),
                            LPARAM(0),
                        );
                    } else if !dlg.0.is_null() {
                        switch_file_dialog_folder(dlg, &chip.full_path);
                    }
                }
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Verifies that a `#32770` window is genuinely a File Open / Save dialog (not a random alert box).
unsafe fn is_real_file_dialog(hwnd: HWND) -> bool {
    if hwnd.0.is_null() || !IsWindowVisible(hwnd).as_bool() {
        return false;
    }
    if crate::hooks::hotkey::window_class_name(hwnd) != "#32770" {
        return false;
    }
    find_dialog_filename_edit(hwnd).is_some()
}

/// Locates the filename `Edit` control inside both modern Vista/Win11 `IFileDialog`
/// (`ComboBoxEx32 -> ComboBox -> Edit`, ctrl ID `0x47C`) and legacy `GetOpenFileName` dialogs.
unsafe fn find_dialog_filename_edit(dlg: HWND) -> Option<HWND> {
    struct SearchCtx {
        found: HWND,
        has_shell_view: bool,
    }
    unsafe extern "system" fn enum_cb(child: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut SearchCtx);
        let mut buf = [0u16; 64];
        let len = GetClassNameW(child, &mut buf) as usize;
        let cls = String::from_utf16_lossy(&buf[..len]);
        if cls == "DUIViewWndClassName" || cls == "SHELLDLL_DefView" || cls == "ToolbarWindow32" {
            ctx.has_shell_view = true;
        }
        let ctrl_id = GetDlgCtrlID(child);
        if cls == "Edit" && (ctrl_id == 0x47C || ctrl_id == 0x480 || ctx.found.0.is_null()) {
            // Prefer the Edit inside ComboBoxEx32 (ctrl ID 0x47C)
            ctx.found = child;
        }
        BOOL(1)
    }

    let mut ctx = SearchCtx {
        found: HWND::default(),
        has_shell_view: false,
    };
    let _ = EnumChildWindows(dlg, Some(enum_cb), LPARAM(&mut ctx as *mut _ as isize));
    if ctx.has_shell_view && !ctx.found.0.is_null() {
        Some(ctx.found)
    } else {
        None
    }
}

/// Classic battle-tested Listary Quick Switch technique:
/// 1. Saves whatever filename the user already typed in the Save/Open filename Edit box.
/// 2. Sets the target folder path into the Edit box and presses Enter (`WM_COMMAND` / `VK_RETURN`),
///    causing Windows `IFileDialog` to navigate directly into that directory.
/// 3. Restores the original typed filename so "Save As" keeps the user's document name intact!
pub fn switch_file_dialog_folder(dlg: HWND, folder_path: &str) -> bool {
    let target = normalize_folder_target(folder_path);
    if target.is_empty() {
        return false;
    }
    unsafe {
        let Some(edit_hwnd) = find_dialog_filename_edit(dlg) else {
            return false;
        };

        // 1. Save existing filename text
        let orig_len = GetWindowTextLengthW(edit_hwnd);
        let orig_text = if orig_len > 0 && orig_len < 512 {
            let mut buf = vec![0u16; (orig_len + 1) as usize];
            let got = GetWindowTextW(edit_hwnd, &mut buf) as usize;
            String::from_utf16_lossy(&buf[..got])
        } else {
            String::new()
        };

        // 2. Inject target folder path + navigate
        let target_w = to_wide(&target);
        SendMessageW(edit_hwnd, WM_SETTEXT, WPARAM(0), LPARAM(target_w.as_ptr() as isize));
        SendMessageW(edit_hwnd, WM_KEYDOWN, WPARAM(VK_RETURN.0 as usize), LPARAM(0));
        SendMessageW(edit_hwnd, WM_KEYUP, WPARAM(VK_RETURN.0 as usize), LPARAM(0));
        // Also send IDOK (1) to dialog in case Enter wasn't consumed by Edit
        SendMessageW(dlg, WM_COMMAND, WPARAM(1), LPARAM(0));

        // 3. Restore saved filename after brief navigation tick
        if !orig_text.is_empty() && !orig_text.contains('\\') && !orig_text.contains(':') {
            let edit_raw = edit_hwnd.0 as isize;
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(90));
                let eh = HWND(edit_raw as *mut _);
                if IsWindow(eh).as_bool() {
                    let orig_w = to_wide(&orig_text);
                    SendMessageW(eh, WM_SETTEXT, WPARAM(0), LPARAM(orig_w.as_ptr() as isize));
                }
            });
        }
        true
    }
}

pub fn normalize_folder_target(path: &str) -> String {
    let p = Path::new(path);
    let dir = if p.is_file() {
        p.parent().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        path.to_string()
    };
    let trimmed = dir.trim().trim_end_matches('\\');
    if trimmed.len() == 2 && trimmed.ends_with(':') {
        format!("{trimmed}\\")
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_drive_root_and_subdir() {
        assert_eq!(normalize_folder_target("D:\\"), "D:\\");
        assert_eq!(normalize_folder_target("D:\\Projects\\Demo\\"), "D:\\Projects\\Demo");
    }
}
