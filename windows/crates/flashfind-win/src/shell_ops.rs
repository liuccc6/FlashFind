//! Native Windows Shell operations: Open, Reveal in Explorer, CF_HDROP Copy File,
//! Copy Text, Open Terminal, Recycle Bin, Properties, Icon Extraction, and IShellWindows
//! live open Explorer folder discovery for Quick Switch.

use crate::util::to_wide;
use flashfind_core::CustomAction;
use std::path::Path;
use windows::core::{Interface, PCWSTR, PWSTR, VARIANT};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, IDispatch,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::UI::Shell::{
    IShellWindows, IWebBrowser2, SHFileOperationW, SHGetFileInfoW, SHOpenFolderAndSelectItems,
    SHParseDisplayName, ShellExecuteExW, ShellExecuteW, ShellWindows, DROPFILES, FOF_ALLOWUNDO,
    FOF_NOCONFIRMATION, FO_DELETE, SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW, SHFILEINFOW,
    SHFILEOPSTRUCTW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, ICONINFO, SW_SHOWNORMAL,
};

const CF_UNICODETEXT_ID: u32 = 13;

pub fn open_item(path: &str) {
    let w = to_wide(path);
    let verb = to_wide("open");
    let parent_dir = Path::new(path)
        .parent()
        .map(|p| to_wide(&p.to_string_lossy()));
    unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(w.as_ptr()),
            PCWSTR::null(),
            parent_dir
                .as_ref()
                .map(|p| PCWSTR(p.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            SW_SHOWNORMAL,
        );
    }
}

pub fn open_as_admin(path: &str) {
    let w = to_wide(path);
    let verb = to_wide("runas");
    unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn relaunch_self_as_admin(args: &str) {
    if let Ok(exe) = std::env::current_exe() {
        let exe_w = to_wide(&exe.to_string_lossy());
        let args_w = to_wide(args);
        let verb = to_wide("runas");
        unsafe {
            ShellExecuteW(
                HWND::default(),
                PCWSTR(verb.as_ptr()),
                PCWSTR(exe_w.as_ptr()),
                PCWSTR(args_w.as_ptr()),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
    }
}

/// Opens Windows Explorer and selects the exact target file.
pub fn reveal_in_explorer(path: &str) {
    let w = to_wide(path);
    unsafe {
        let mut pidl = std::ptr::null_mut();
        if SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None).is_ok()
            && !pidl.is_null()
        {
            let _ = SHOpenFolderAndSelectItems(pidl, None, 0);
            CoTaskMemFree(Some(pidl as *const _));
        } else {
            // Fallback: explorer.exe /select,"path"
            let explorer = to_wide("explorer.exe");
            let arg = to_wide(&format!("/select,\"{path}\""));
            ShellExecuteW(
                HWND::default(),
                PCWSTR::null(),
                PCWSTR(explorer.as_ptr()),
                PCWSTR(arg.as_ptr()),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
    }
}

/// Opens Windows Terminal (or falls back to PowerShell) directly in the folder.
pub fn open_terminal_here(path: &str, is_dir: bool) {
    let dir = if is_dir {
        path.to_string()
    } else {
        Path::new(path)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "C:\\".to_string())
    };
    let wt = to_wide("wt.exe");
    let wt_args = to_wide(&format!("-d \"{dir}\""));
    let res = unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR::null(),
            PCWSTR(wt.as_ptr()),
            PCWSTR(wt_args.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if (res.0 as isize) <= 32 {
        let ps = to_wide("powershell.exe");
        let ps_args = to_wide(&format!("-NoExit -Command Set-Location -LiteralPath '{dir}'"));
        unsafe {
            ShellExecuteW(
                HWND::default(),
                PCWSTR::null(),
                PCWSTR(ps.as_ptr()),
                PCWSTR(ps_args.as_ptr()),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
    }
}

/// Copies Unicode text to Windows clipboard.
pub fn copy_text_to_clipboard(text: &str) {
    let wide = to_wide(text);
    let byte_len = wide.len() * 2;
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) {
            let ptr = GlobalLock(hmem);
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, ptr as *mut u8, byte_len);
                let _ = GlobalUnlock(hmem);
                let _ = SetClipboardData(CF_UNICODETEXT_ID, HANDLE(hmem.0));
            }
        }
        let _ = CloseClipboard();
    }
}

/// Copies the actual file (`CF_HDROP`) to clipboard so the user can Ctrl+V straight
/// into WeChat, QQ, File Explorer, or any app!
pub fn copy_file_to_clipboard(path: &str) {
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    wide.push(0); // null terminate path
    wide.push(0); // double-null terminate CF_HDROP list
    let header_size = std::mem::size_of::<DROPFILES>();
    let total_bytes = header_size + wide.len() * 2;

    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, total_bytes) {
            let ptr = GlobalLock(hmem) as *mut u8;
            if !ptr.is_null() {
                let df = DROPFILES {
                    pFiles: header_size as u32,
                    pt: POINT { x: 0, y: 0 },
                    fNC: false.into(),
                    fWide: true.into(),
                };
                std::ptr::write(ptr as *mut DROPFILES, df);
                std::ptr::copy_nonoverlapping(
                    wide.as_ptr() as *const u8,
                    ptr.add(header_size),
                    wide.len() * 2,
                );
                let _ = GlobalUnlock(hmem);
                let _ = SetClipboardData(CF_HDROP.0 as u32, HANDLE(hmem.0));
            }
        }
        let _ = CloseClipboard();
    }
}

/// Sends a file or folder safely to the Windows Recycle Bin (undoable).
pub fn move_to_recycle_bin(path: &str) -> bool {
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    wide.push(0);
    wide.push(0);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: HWND::default(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(wide.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0) as u16,
        fAnyOperationsAborted: false.into(),
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: PCWSTR::null(),
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    rc == 0 && !op.fAnyOperationsAborted.as_bool()
}

pub fn show_file_properties(path: &str) {
    let verb = to_wide("properties");
    let file = to_wide(path);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        hwnd: HWND::default(),
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR::null(),
        lpDirectory: PCWSTR::null(),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        let _ = ShellExecuteExW(&mut sei);
    }
}

pub fn run_custom_action(action: &CustomAction, path: &str, is_dir: bool) {
    let dir = if is_dir {
        path.to_string()
    } else {
        Path::new(path)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let name = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let args = action
        .args
        .replace("{path}", path)
        .replace("{dir}", &dir)
        .replace("{name}", &name);
    let cmd_w = to_wide(&action.command);
    let args_w = to_wide(&args);
    let dir_w = to_wide(&dir);
    unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR::null(),
            PCWSTR(cmd_w.as_ptr()),
            PCWSTR(args_w.as_ptr()),
            PCWSTR(dir_w.as_ptr()),
            SW_SHOWNORMAL,
        );
    }
}

/// Discovers all currently open Windows File Explorer folder paths using COM `IShellWindows`.
/// Used by Quick Switch so pressing `Ctrl+G` in any Open/Save dialog jumps straight to your
/// open Explorer folder!
pub fn get_open_explorer_folders() -> Vec<String> {
    let mut folders = Vec::new();
    unsafe {
        let Ok(shell_windows): Result<IShellWindows, _> =
            CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)
        else {
            return folders;
        };
        let Ok(count) = shell_windows.Count() else {
            return folders;
        };
        for i in 0..count {
            let idx = VARIANT::from(i);
            let Ok(disp): Result<IDispatch, _> = shell_windows.Item(&idx) else {
                continue;
            };
            let Ok(wb): Result<IWebBrowser2, _> = disp.cast() else {
                continue;
            };
            let Ok(url_bstr) = wb.LocationURL() else {
                continue;
            };
            let url = url_bstr.to_string();
            if let Some(local_path) = file_url_to_windows_path(&url) {
                if Path::new(&local_path).is_dir()
                    && !folders.iter().any(|f: &String| f.eq_ignore_ascii_case(&local_path))
                {
                    folders.push(local_path);
                }
            }
        }
    }
    folders
}

pub fn file_url_to_windows_path(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("file:///")
        .or_else(|| url.strip_prefix("FILE:///"))?;
    let decoded = percent_decode(rest);
    let win_path = decoded.replace('/', "\\");
    if win_path.len() >= 2 {
        Some(win_path)
    } else {
        None
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Extracts the native Windows shell icon for a file/folder/extension as 32x32 premultiplied BGRA
/// pixels ready for Direct2D bitmap creation.
pub fn extract_icon_bgra(path: &str, is_dir: bool) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let mut sfi = SHFILEINFOW::default();
        // For actual .exe/.lnk/.ico fetch real file icon; for regular files use extension fast-path
        let lower = path.to_ascii_lowercase();
        let use_real_file = !is_dir
            && (lower.ends_with(".exe") || lower.ends_with(".lnk") || lower.ends_with(".ico"));

        let (query_str, attrs, flags) = if is_dir {
            (
                "folder".to_string(),
                FILE_ATTRIBUTE_DIRECTORY,
                SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
            )
        } else if use_real_file {
            (path.to_string(), FILE_ATTRIBUTE_NORMAL, SHGFI_ICON | SHGFI_LARGEICON)
        } else {
            let ext = Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| format!("file.{e}"))
                .unwrap_or_else(|| "file.bin".to_string());
            (
                ext,
                FILE_ATTRIBUTE_NORMAL,
                SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
            )
        };

        let w = to_wide(&query_str);
        let res = SHGetFileInfoW(
            PCWSTR(w.as_ptr()),
            attrs,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        );
        if res == 0 || sfi.hIcon.is_invalid() {
            return None;
        }

        let mut icon_info = ICONINFO::default();
        if GetIconInfo(sfi.hIcon, &mut icon_info).is_err() {
            let _ = DestroyIcon(sfi.hIcon);
            return None;
        }

        let w_px = 32i32;
        let h_px = 32i32;
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w_px,
                biHeight: -h_px, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut pixels = vec![0u8; (w_px * h_px * 4) as usize];
        let hdc = CreateCompatibleDC(None);
        let lines = if !icon_info.hbmColor.is_invalid() {
            GetDIBits(
                hdc,
                icon_info.hbmColor,
                0,
                h_px as u32,
                Some(pixels.as_mut_ptr() as *mut _),
                &mut bi,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };
        let _ = DeleteDC(hdc);
        if !icon_info.hbmColor.is_invalid() {
            let _ = DeleteObject(icon_info.hbmColor);
        }
        if !icon_info.hbmMask.is_invalid() {
            let _ = DeleteObject(icon_info.hbmMask);
        }
        let _ = DestroyIcon(sfi.hIcon);

        if lines == 0 {
            return None;
        }

        // Ensure valid alpha (some legacy icons have 0 alpha channel across all pixels)
        let any_alpha = pixels.chunks_exact(4).any(|px| px[3] != 0);
        if !any_alpha {
            for px in pixels.chunks_exact_mut(4) {
                if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                    px[3] = 255;
                }
            }
        } else {
            // Premultiply RGB by Alpha for Direct2D `D2D1_ALPHA_MODE_PREMULTIPLIED`
            for px in pixels.chunks_exact_mut(4) {
                let a = px[3] as u16;
                px[0] = ((px[0] as u16 * a) / 255) as u8;
                px[1] = ((px[1] as u16 * a) / 255) as u8;
                px[2] = ((px[2] as u16 * a) / 255) as u8;
            }
        }

        Some((w_px as u32, h_px as u32, pixels))
    }
}

/// Ensures HGLOBAL compiler warning never fires if unused.
pub fn _keep_hglobal_import(_: HGLOBAL) {}
pub fn _keep_pwstr_import(_: PWSTR) {}
