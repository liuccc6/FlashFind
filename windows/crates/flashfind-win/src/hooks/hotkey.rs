//! Global Low-Level Keyboard Hook (`WH_KEYBOARD_LL`):
//! 1. Double-Tap Ctrl to toggle FlashFind anywhere (zero false triggers on Ctrl+C/V/S).
//! 2. `Ctrl+G` inside Windows Open/Save file dialogs triggers Quick Switch instant jump!
//! 3. Explorer / Desktop Find-As-You-Type: typing a letter directly in Explorer summons FlashFind.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::time::Instant;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LWIN, VK_MENU, VK_RCONTROL,
    VK_RMENU, VK_RWIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetClassNameW, GetForegroundWindow, PostMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_KEYUP,
    WM_SYSKEYDOWN,
};

pub const WM_FF_TOGGLE_LAUNCHER: u32 = WM_APP + 10;
pub const WM_FF_QUICK_SWITCH_HOTKEY: u32 = WM_APP + 11;
pub const WM_FF_EXPLORER_FAYT_CHAR: u32 = WM_APP + 12;
pub const WM_FF_INDEX_UPDATED: u32 = WM_APP + 13;
pub const WM_FF_TRAY_EVENT: u32 = WM_APP + 14;
pub const WM_FF_QUICK_SWITCH_PICK: u32 = WM_APP + 15;
pub const WM_FF_SEARCH_READY: u32 = WM_APP + 16;
pub const WM_FF_SETTINGS_CHANGED: u32 = WM_APP + 17;
pub const WM_FF_TRY_QUERY: u32 = WM_APP + 18;

static TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static ENABLE_DOUBLE_CTRL: AtomicBool = AtomicBool::new(true);
static ENABLE_QUICK_SWITCH: AtomicBool = AtomicBool::new(true);
static ENABLE_EXPLORER_FAYT: AtomicBool = AtomicBool::new(true);
static DOUBLE_CTRL_MS: AtomicU32 = AtomicU32::new(380);
static LAUNCHER_VISIBLE: AtomicBool = AtomicBool::new(false);

pub struct GlobalHookGuard {
    hhook: HHOOK,
}

impl Drop for GlobalHookGuard {
    fn drop(&mut self) {
        if !self.hhook.is_invalid() {
            unsafe {
                let _ = UnhookWindowsHookEx(self.hhook);
            }
        }
    }
}

pub fn set_launcher_visible_flag(visible: bool) {
    LAUNCHER_VISIBLE.store(visible, Ordering::Relaxed);
}

pub fn configure_hooks(double_ctrl: bool, interval_ms: u32, quick_switch: bool, explorer_fayt: bool) {
    ENABLE_DOUBLE_CTRL.store(double_ctrl, Ordering::Relaxed);
    DOUBLE_CTRL_MS.store(interval_ms.clamp(180, 750), Ordering::Relaxed);
    ENABLE_QUICK_SWITCH.store(quick_switch, Ordering::Relaxed);
    ENABLE_EXPLORER_FAYT.store(explorer_fayt, Ordering::Relaxed);
}

pub fn install_keyboard_hook(target_hwnd: HWND) -> Option<GlobalHookGuard> {
    TARGET_HWND.store(target_hwnd.0 as isize, Ordering::Relaxed);
    let hhook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), None, 0).ok()? };
    Some(GlobalHookGuard { hhook })
}

// Single-threaded state owned exclusively by the hook callback thread (main UI thread)
struct CtrlState {
    ctrl_down: bool,
    dirtied_by_other_key: bool,
    last_clean_tap: Option<Instant>,
}

thread_local! {
    static CTRL_STATE: std::cell::RefCell<CtrlState> = std::cell::RefCell::new(CtrlState {
        ctrl_down: false,
        dirtied_by_other_key: false,
        last_clean_tap: None,
    });
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let vk = kb.vkCode as u16;
        let msg = wparam.0 as u32;
        let is_ctrl = vk == VK_LCONTROL.0 || vk == VK_RCONTROL.0 || vk == VK_CONTROL.0;
        let target = HWND(TARGET_HWND.load(Ordering::Relaxed) as *mut _);

        // 1. Double-Tap Ctrl state machine
        if ENABLE_DOUBLE_CTRL.load(Ordering::Relaxed) {
            CTRL_STATE.with(|cell| {
                let mut st = cell.borrow_mut();
                if is_ctrl {
                    if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                        if !st.ctrl_down {
                            st.ctrl_down = true;
                            st.dirtied_by_other_key = false;
                        }
                    } else if msg == WM_KEYUP {
                        if st.ctrl_down {
                            st.ctrl_down = false;
                            if !st.dirtied_by_other_key {
                                let now = Instant::now();
                                let max_ms = DOUBLE_CTRL_MS.load(Ordering::Relaxed) as u128;
                                if let Some(prev) = st.last_clean_tap {
                                    if now.duration_since(prev).as_millis() <= max_ms {
                                        st.last_clean_tap = None;
                                        if !target.0.is_null() {
                                            let _ = PostMessageW(
                                                target,
                                                WM_FF_TOGGLE_LAUNCHER,
                                                WPARAM(0),
                                                LPARAM(0),
                                            );
                                        }
                                        return;
                                    }
                                }
                                st.last_clean_tap = Some(now);
                            } else {
                                st.last_clean_tap = None;
                            }
                        }
                    }
                } else if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                    if st.ctrl_down {
                        st.dirtied_by_other_key = true;
                    }
                    st.last_clean_tap = None;
                }
            });
        }

        // 2. Quick Switch `Ctrl+G` inside Open/Save dialogs (#32770)
        if ENABLE_QUICK_SWITCH.load(Ordering::Relaxed)
            && msg == WM_KEYDOWN
            && vk == b'G' as u16
            && is_key_down(VK_CONTROL.0)
            && !is_key_down(VK_MENU.0)
        {
            let fg = GetForegroundWindow();
            if is_file_dialog_window(fg) && !target.0.is_null() {
                let _ = PostMessageW(
                    target,
                    WM_FF_QUICK_SWITCH_HOTKEY,
                    WPARAM(fg.0 as usize),
                    LPARAM(0),
                );
                return LRESULT(1); // consume Ctrl+G so the dialog doesn't beep
            }
        }

        // 3. Explorer / Desktop Find-As-You-Type (when launcher is hidden & no modifier held)
        if ENABLE_EXPLORER_FAYT.load(Ordering::Relaxed)
            && !LAUNCHER_VISIBLE.load(Ordering::Relaxed)
            && msg == WM_KEYDOWN
            && !is_key_down(VK_CONTROL.0)
            && !is_key_down(VK_MENU.0)
            && !is_key_down(VK_LMENU.0)
            && !is_key_down(VK_RMENU.0)
            && !is_key_down(VK_LWIN.0)
            && !is_key_down(VK_RWIN.0)
            && is_fayt_trigger_vk(vk)
        {
            let fg = GetForegroundWindow();
            if is_explorer_or_desktop_window(fg) && !is_focused_in_edit_control() {
                if !target.0.is_null() {
                    let ch = (vk as u8).to_ascii_lowercase() as usize;
                    let _ = PostMessageW(target, WM_FF_EXPLORER_FAYT_CHAR, WPARAM(ch), LPARAM(fg.0 as isize));
                }
            }
        }
    }

    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

#[inline]
unsafe fn is_key_down(vk: u16) -> bool {
    (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0
}

#[inline]
fn is_fayt_trigger_vk(vk: u16) -> bool {
    (b'A' as u16..=b'Z' as u16).contains(&vk)
}

pub unsafe fn window_class_name(hwnd: HWND) -> String {
    if hwnd.0.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 128];
    let len = GetClassNameW(hwnd, &mut buf) as usize;
    String::from_utf16_lossy(&buf[..len])
}

pub unsafe fn is_file_dialog_window(hwnd: HWND) -> bool {
    window_class_name(hwnd) == "#32770"
}

unsafe fn is_explorer_or_desktop_window(hwnd: HWND) -> bool {
    let cls = window_class_name(hwnd);
    cls == "CabinetWClass" || cls == "Progman" || cls == "WorkerW"
}

/// Checks via GUI thread info whether the currently focused child control is an Edit/Search box
/// (so renaming a file or typing in Explorer's address bar NEVER gets hijacked!).
unsafe fn is_focused_in_edit_control() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO};
    let fg = GetForegroundWindow();
    let tid = GetWindowThreadProcessId(fg, None);
    let mut gti = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    if GetGUIThreadInfo(tid, &mut gti).is_ok() && !gti.hwndFocus.0.is_null() {
        let cls = window_class_name(gti.hwndFocus);
        if cls.contains("Edit")
            || cls.contains("RichEdit")
            || cls.contains("SearchBox")
            || cls.contains("AutoSuggest")
            || cls.contains("TextBox")
        {
            return true;
        }
    }
    false
}
