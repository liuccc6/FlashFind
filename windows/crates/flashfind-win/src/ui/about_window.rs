//! Native Win32 + Direct2D "About, Auto-Start & Contact Author" window.
//! Embeds the author's WeChat contact & reward QR codes statically offline via `include_bytes!`
//! and decodes them with Windows WIC in memory (zero network, zero external asset files!).

use crate::util::{
    is_autostart_enabled, set_autostart, should_use_dark_mode, to_wide,
};
use flashfind_core::ThemeMode;
use flashfind_indexer::service::is_service_installed;
use crate::shell_ops::relaunch_self_as_admin;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{InvalidateRect, ValidateRect};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetSystemMetrics,
    GetWindowLongPtrW, IsWindow, RegisterClassW, SetForegroundWindow, SetWindowLongPtrW,
    ShowWindow, GWLP_USERDATA, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, WM_DESTROY, WM_LBUTTONDOWN,
    WM_PAINT, WNDCLASSW, WS_CAPTION, WS_EX_TOPMOST, WS_OVERLAPPED, WS_SYSMENU,
};

const ABOUT_CLASS: &str = "FlashFindAboutContactWindow";
const WIN_W: i32 = 580;
const WIN_H: i32 = 540;

static QR_CONTACT_BYTES: &[u8] = include_bytes!("../../assets/wechat_contact.jpg");
static QR_REWARD_BYTES: &[u8] = include_bytes!("../../assets/wechat_reward.jpg");

struct DecodedImg {
    w: u32,
    h: u32,
    pbgra: Vec<u8>,
}

struct AboutState {
    hwnd: HWND,
    dark: bool,
    autostart_on: bool,
    service_installed: bool,
    factory: ID2D1Factory,
    _dwrite: IDWriteFactory,
    rt: Option<ID2D1HwndRenderTarget>,
    fmt_title: IDWriteTextFormat,
    fmt_sub: IDWriteTextFormat,
    fmt_btn: IDWriteTextFormat,
    fmt_card_title: IDWriteTextFormat,
    fmt_card_sub: IDWriteTextFormat,
    qr_contact_raw: Option<DecodedImg>,
    qr_reward_raw: Option<DecodedImg>,
    qr_contact_bmp: Option<ID2D1Bitmap>,
    qr_reward_bmp: Option<ID2D1Bitmap>,
    btn_autostart_rect: D2D_RECT_F,
    btn_service_rect: D2D_RECT_F,
}

static mut ABOUT_HWND_SINGLETON: HWND = HWND(std::ptr::null_mut());

pub fn show_about_window(theme_mode: ThemeMode) {
    unsafe {
        if !ABOUT_HWND_SINGLETON.0.is_null() && IsWindow(ABOUT_HWND_SINGLETON).as_bool() {
            let _ = ShowWindow(ABOUT_HWND_SINGLETON, SW_SHOW);
            let _ = SetForegroundWindow(ABOUT_HWND_SINGLETON);
            return;
        }

        let dark = should_use_dark_mode(theme_mode);
        let Ok(factory): Result<ID2D1Factory, _> =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
        else {
            return;
        };
        let Ok(dwrite): Result<IDWriteFactory, _> = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
        else {
            return;
        };

        let Ok(fmt_title) = make_fmt(&dwrite, 20.0, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER) else { return };
        let Ok(fmt_sub) = make_fmt(&dwrite, 12.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER) else { return };
        let Ok(fmt_btn) = make_fmt(&dwrite, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER) else { return };
        let Ok(fmt_card_title) = make_fmt(&dwrite, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER) else { return };
        let Ok(fmt_card_sub) = make_fmt(&dwrite, 11.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER) else { return };

        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cls = to_wide(ABOUT_CLASS);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(about_wnd_proc),
            hInstance: hinst.into(),
            hIcon: crate::ui::tray::load_app_icon(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        let x = ((sw - WIN_W) / 2).max(40);
        let y = ((sh - WIN_H) / 2).max(40);

        let title = to_wide("关于 闪搜 FlashFind · 开机自启与联系作者");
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

        let state = Box::new(AboutState {
            hwnd,
            dark,
            autostart_on: is_autostart_enabled(),
            service_installed: is_service_installed(),
            factory,
            _dwrite: dwrite,
            rt: None,
            fmt_title,
            fmt_sub,
            fmt_btn,
            fmt_card_title,
            fmt_card_sub,
            qr_contact_raw: decode_jpeg_mem_wic(QR_CONTACT_BYTES, 200),
            qr_reward_raw: decode_jpeg_mem_wic(QR_REWARD_BYTES, 200),
            qr_contact_bmp: None,
            qr_reward_bmp: None,
            btn_autostart_rect: D2D_RECT_F::default(),
            btn_service_rect: D2D_RECT_F::default(),
        });

        let ptr = Box::into_raw(state);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        ABOUT_HWND_SINGLETON = hwnd;

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(hwnd, None, false);
    }
}

#[inline]
const fn c(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

impl AboutState {
    fn paint(&mut self) {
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
                    if let Some(raw) = &self.qr_contact_raw {
                        self.qr_contact_bmp = create_d2d_bmp(&rt, raw);
                    }
                    if let Some(raw) = &self.qr_reward_raw {
                        self.qr_reward_bmp = create_d2d_bmp(&rt, raw);
                    }
                    self.rt = Some(rt);
                }
            }
            let Some(rt) = self.rt.as_ref() else {
                return;
            };
            let _ = rt.Resize(&D2D_SIZE_U { width: px_w, height: px_h });

            let bg = if self.dark { c(22, 26, 34, 1.0) } else { c(247, 249, 253, 1.0) };
            let card = if self.dark { c(32, 37, 48, 1.0) } else { c(255, 255, 255, 1.0) };
            let fg = if self.dark { c(242, 245, 250, 1.0) } else { c(24, 30, 42, 1.0) };
            let muted = if self.dark { c(154, 165, 184, 1.0) } else { c(95, 108, 128, 1.0) };
            let accent = c(56, 130, 246, 1.0);
            let green = c(16, 185, 129, 1.0);
            let white = c(255, 255, 255, 1.0);

            rt.BeginDraw();
            rt.Clear(Some(&bg));

            let Ok(card_br) = rt.CreateSolidColorBrush(&card, None) else { let _ = rt.EndDraw(None, None); return; };
            let Ok(fg_br) = rt.CreateSolidColorBrush(&fg, None) else { let _ = rt.EndDraw(None, None); return; };
            let Ok(muted_br) = rt.CreateSolidColorBrush(&muted, None) else { let _ = rt.EndDraw(None, None); return; };
            let Ok(accent_br) = rt.CreateSolidColorBrush(&accent, None) else { let _ = rt.EndDraw(None, None); return; };
            let Ok(green_br) = rt.CreateSolidColorBrush(&green, None) else { let _ = rt.EndDraw(None, None); return; };
            let Ok(white_br) = rt.CreateSolidColorBrush(&white, None) else { let _ = rt.EndDraw(None, None); return; };

            // Header
            draw_txt(rt, "⚡ 闪搜 · FlashFind v1.0.0", &self.fmt_title, D2D_RECT_F { left: 16.0, top: 16.0, right: w - 16.0, bottom: 48.0 }, &fg_br);
            draw_txt(
                rt,
                "纯 Rust 原生极速文件搜索 · 100% 离线零联网 · MIT 永久免费开源\nGitHub: github.com/liuccc6/FlashFind",
                &self.fmt_sub,
                D2D_RECT_F { left: 20.0, top: 50.0, right: w - 20.0, bottom: 88.0 },
                &muted_br,
            );

            // Auto-start & Service Action Buttons
            let btn_y = 98.0;
            let btn_h = 38.0;
            let half = (w - 52.0) * 0.5;
            self.btn_autostart_rect = D2D_RECT_F {
                left: 20.0,
                top: btn_y,
                right: 20.0 + half,
                bottom: btn_y + btn_h,
            };
            self.btn_service_rect = D2D_RECT_F {
                left: 32.0 + half,
                top: btn_y,
                right: w - 20.0,
                bottom: btn_y + btn_h,
            };

            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: self.btn_autostart_rect, radiusX: 10.0, radiusY: 10.0 },
                if self.autostart_on { &green_br } else { &accent_br },
            );
            draw_txt(
                rt,
                if self.autostart_on { "✅ 开机自启：已开启（点击关闭）" } else { "🚀 开启开机静默自启动" },
                &self.fmt_btn,
                self.btn_autostart_rect,
                &white_br,
            );

            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: self.btn_service_rect, radiusX: 10.0, radiusY: 10.0 },
                &card_br,
            );
            draw_txt(
                rt,
                if self.service_installed { "🛡️ 本地 NTFS 服务已安装（卸载）" } else { "⚡ 安装 NTFS 免 UAC 服务" },
                &self.fmt_btn,
                self.btn_service_rect,
                &fg_br,
            );

            // Contact & Reward QR Cards
            let card_top = 152.0;
            let card_bot = h - 18.0;
            let left_card = D2D_RECT_F { left: 20.0, top: card_top, right: 20.0 + half, bottom: card_bot };
            let right_card = D2D_RECT_F { left: 32.0 + half, top: card_top, right: w - 20.0, bottom: card_bot };

            rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: left_card, radiusX: 12.0, radiusY: 12.0 }, &card_br);
            rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: right_card, radiusX: 12.0, radiusY: 12.0 }, &card_br);

            let qr_size = 196.0f32.min(half - 32.0);
            if let Some(bmp) = &self.qr_contact_bmp {
                let qx = left_card.left + (half - qr_size) * 0.5;
                let qy = card_top + 18.0;
                rt.DrawBitmap(
                    bmp,
                    Some(&D2D_RECT_F { left: qx, top: qy, right: qx + qr_size, bottom: qy + qr_size }),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
            draw_txt(rt, "💬 微信联系作者", &self.fmt_card_title, D2D_RECT_F { left: left_card.left + 8.0, top: card_top + qr_size + 26.0, right: left_card.right - 8.0, bottom: card_top + qr_size + 52.0 }, &fg_br);
            draw_txt(rt, "Bug 反馈 · 新功能建议\n本地效率工具交流", &self.fmt_card_sub, D2D_RECT_F { left: left_card.left + 8.0, top: card_top + qr_size + 54.0, right: left_card.right - 8.0, bottom: card_bot - 10.0 }, &muted_br);

            if let Some(bmp) = &self.qr_reward_bmp {
                let qx = right_card.left + (half - qr_size) * 0.5;
                let qy = card_top + 18.0;
                rt.DrawBitmap(
                    bmp,
                    Some(&D2D_RECT_F { left: qx, top: qy, right: qx + qr_size, bottom: qy + qr_size }),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
            draw_txt(rt, "☕ 请作者喝杯咖啡", &self.fmt_card_title, D2D_RECT_F { left: right_card.left + 8.0, top: card_top + qr_size + 26.0, right: right_card.right - 8.0, bottom: card_top + qr_size + 52.0 }, &fg_br);
            draw_txt(rt, "川 的赞赏码 · 感谢每一份鼓励\n让好用的开源工具持续迭代", &self.fmt_card_sub, D2D_RECT_F { left: right_card.left + 8.0, top: card_top + qr_size + 54.0, right: right_card.right - 8.0, bottom: card_bot - 10.0 }, &muted_br);

            let _ = rt.EndDraw(None, None);
        }
    }
}

unsafe extern "system" fn about_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AboutState;
    if !ptr.is_null() {
        let st = &mut *ptr;
        match msg {
            WM_PAINT => {
                st.paint();
                let _ = ValidateRect(hwnd, None);
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                if hit(st.btn_autostart_rect, x, y) {
                    let target = !st.autostart_on;
                    if set_autostart(target) {
                        st.autostart_on = is_autostart_enabled();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }
                if hit(st.btn_service_rect, x, y) {
                    if st.service_installed {
                        relaunch_self_as_admin("--uninstall-service");
                    } else {
                        relaunch_self_as_admin("--install-service");
                    }
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                }
            }
            WM_DESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                ABOUT_HWND_SINGLETON = HWND(std::ptr::null_mut());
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
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat, String> {
    let f = to_wide("Microsoft YaHei UI");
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
    let _ = fmt.SetTextAlignment(align);
    let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
    let _ = DWRITE_TEXT_ALIGNMENT_LEADING;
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

unsafe fn create_d2d_bmp(rt: &ID2D1HwndRenderTarget, img: &DecodedImg) -> Option<ID2D1Bitmap> {
    let bp = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    rt.CreateBitmap(
        D2D_SIZE_U { width: img.w, height: img.h },
        Some(img.pbgra.as_ptr() as *const _),
        img.w * 4,
        &bp,
    )
    .ok()
}

fn decode_jpeg_mem_wic(bytes: &[u8], max_side: u32) -> Option<DecodedImg> {
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut ow = 0u32;
        let mut oh = 0u32;
        frame.GetSize(&mut ow, &mut oh).ok()?;
        if ow == 0 || oh == 0 {
            return None;
        }
        let scale = (max_side as f32 / ow.max(oh) as f32).min(1.0);
        let dw = ((ow as f32 * scale).round() as u32).max(1);
        let dh = ((oh as f32 * scale).round() as u32).max(1);

        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler.Initialize(&frame, dw, dh, WICBitmapInterpolationModeFant).ok()?;
        let conv = factory.CreateFormatConverter().ok()?;
        conv.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;
        let stride = dw * 4;
        let mut pbgra = vec![0u8; (stride * dh) as usize];
        conv.CopyPixels(std::ptr::null(), stride, &mut pbgra).ok()?;
        Some(DecodedImg { w: dw, h: dh, pbgra })
    }
}
