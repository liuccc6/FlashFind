//! Minimal Win32 System Tray icon & context menu.

use crate::hooks::hotkey::WM_FF_TRAY_EVENT;
use crate::util::{is_autostart_enabled, to_wide};
use flashfind_indexer::service::is_service_installed;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW, SetForegroundWindow,
    TrackPopupMenu, HICON, IDI_APPLICATION, MF_CHECKED, MF_SEPARATOR, MF_STRING, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN,
};

pub const CMD_TRAY_OPEN: u32 = 4001;
pub const CMD_TRAY_REBUILD: u32 = 4002;
pub const CMD_TRAY_TOGGLE_QS: u32 = 4003;
pub const CMD_TRAY_SERVICE: u32 = 4004;
pub const CMD_TRAY_AUTOSTART: u32 = 4005;
pub const CMD_TRAY_CONFIG: u32 = 4006;
pub const CMD_TRAY_ABOUT: u32 = 4007;
pub const CMD_TRAY_SETTINGS: u32 = 4008;
pub const CMD_TRAY_EXIT: u32 = 4009;

/// Loads our embedded custom high-end FlashFind icon (Resource ID 1), falling back gracefully.
pub fn load_app_icon() -> HICON {
    unsafe {
        if let Ok(hinst) = GetModuleHandleW(None) {
            if let Ok(ico) = LoadIconW(hinst, PCWSTR(1 as *const u16)) {
                if !ico.is_invalid() {
                    return ico;
                }
            }
        }
        LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
    }
}

pub struct TrayIcon {
    hwnd: HWND,
    added: bool,
}

impl TrayIcon {
    pub fn add(hwnd: HWND) -> Self {
        unsafe {
            let hicon = load_app_icon();
            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: WM_FF_TRAY_EVENT,
                hIcon: hicon,
                ..Default::default()
            };
            let tip = to_wide("闪搜 FlashFind · 双击 Ctrl 极速搜索（纯离线）");
            let copy_len = tip.len().min(nid.szTip.len() - 1);
            nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
            let ok = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
            Self { hwnd, added: ok }
        }
    }

    pub fn show_context_menu(&self, quick_switch_enabled: bool) {
        unsafe {
            let Ok(hmenu) = CreatePopupMenu() else {
                return;
            };
            let add_item = |id: u32, text: &str, checked: bool| {
                let w = to_wide(text);
                let flags = if checked {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING
                };
                let _ = AppendMenuW(hmenu, flags, id as usize, PCWSTR(w.as_ptr()));
            };

            add_item(CMD_TRAY_OPEN, "打开闪搜 (双击 Ctrl)", false);
            add_item(CMD_TRAY_REBUILD, "立即重建全盘索引", false);
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            add_item(
                CMD_TRAY_TOGGLE_QS,
                "启用 Quick Switch 对话框直达 (Ctrl+G)",
                quick_switch_enabled,
            );
            let svc_installed = is_service_installed();
            add_item(
                CMD_TRAY_SERVICE,
                if svc_installed {
                    "卸载本地 NTFS 免 UAC 后台服务"
                } else {
                    "安装本地 NTFS 免 UAC 后台服务（推荐）"
                },
                svc_installed,
            );
            add_item(CMD_TRAY_SETTINGS, "⚙ 设置（主题 / 自启 / 高级语法教学）", false);
            add_item(CMD_TRAY_AUTOSTART, "开机静默自启动", is_autostart_enabled());
            add_item(CMD_TRAY_CONFIG, "打开配置文件 (config.toml)", false);
            add_item(CMD_TRAY_ABOUT, "💬 关于闪搜 · 联系作者与赞赏", false);
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            add_item(CMD_TRAY_EXIT, "退出闪搜", false);

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = TrackPopupMenu(
                hmenu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(hmenu);
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.added {
            unsafe {
                let nid = NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: self.hwnd,
                    uID: 1,
                    ..Default::default()
                };
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
        }
    }
}
