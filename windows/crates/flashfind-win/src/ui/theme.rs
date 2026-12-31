//! Refined Windows 11 Dark & Light color palettes for Direct2D rendering.

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Foundation::COLORREF;

#[derive(Clone, Copy)]
pub struct Palette {
    pub window_bg: D2D1_COLOR_F,
    pub window_border: D2D1_COLOR_F,
    pub input_bg: D2D1_COLOR_F,
    pub input_bg_gdi: COLORREF,
    pub input_fg_gdi: COLORREF,
    pub text_primary: D2D1_COLOR_F,
    pub text_secondary: D2D1_COLOR_F,
    pub text_muted: D2D1_COLOR_F,
    pub accent: D2D1_COLOR_F,
    pub accent_soft: D2D1_COLOR_F,
    pub row_selected: D2D1_COLOR_F,
    pub row_hover: D2D1_COLOR_F,
    pub pill_bg: D2D1_COLOR_F,
    pub pill_active_bg: D2D1_COLOR_F,
    pub pill_active_fg: D2D1_COLOR_F,
    pub divider: D2D1_COLOR_F,
    pub calc_bg: D2D1_COLOR_F,
    pub calc_accent: D2D1_COLOR_F,
    pub preview_bg: D2D1_COLOR_F,
    pub action_overlay_bg: D2D1_COLOR_F,
    pub badge_recent: D2D1_COLOR_F,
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

#[inline]
const fn gdi_rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            window_bg: rgba(24, 27, 34, 0.98),
            window_border: rgba(70, 82, 102, 0.55),
            input_bg: rgba(33, 37, 47, 1.0),
            input_bg_gdi: gdi_rgb(33, 37, 47),
            input_fg_gdi: gdi_rgb(242, 245, 250),
            text_primary: rgba(242, 245, 250, 1.0),
            text_secondary: rgba(160, 170, 188, 1.0),
            text_muted: rgba(114, 124, 144, 1.0),
            accent: rgba(94, 162, 255, 1.0),
            accent_soft: rgba(94, 162, 255, 0.16),
            row_selected: rgba(66, 118, 214, 0.30),
            row_hover: rgba(255, 255, 255, 0.05),
            pill_bg: rgba(42, 47, 59, 1.0),
            pill_active_bg: rgba(58, 126, 245, 1.0),
            pill_active_fg: rgba(255, 255, 255, 1.0),
            divider: rgba(255, 255, 255, 0.08),
            calc_bg: rgba(34, 52, 74, 0.95),
            calc_accent: rgba(92, 214, 164, 1.0),
            preview_bg: rgba(20, 23, 29, 1.0),
            action_overlay_bg: rgba(30, 34, 44, 0.99),
            badge_recent: rgba(72, 199, 142, 1.0),
        }
    }

    pub fn light() -> Self {
        Self {
            window_bg: rgba(250, 251, 254, 0.98),
            window_border: rgba(196, 206, 222, 0.9),
            input_bg: rgba(241, 244, 249, 1.0),
            input_bg_gdi: gdi_rgb(241, 244, 249),
            input_fg_gdi: gdi_rgb(24, 29, 39),
            text_primary: rgba(24, 29, 39, 1.0),
            text_secondary: rgba(96, 107, 125, 1.0),
            text_muted: rgba(140, 150, 168, 1.0),
            accent: rgba(37, 99, 235, 1.0),
            accent_soft: rgba(37, 99, 235, 0.12),
            row_selected: rgba(37, 99, 235, 0.14),
            row_hover: rgba(15, 23, 42, 0.045),
            pill_bg: rgba(232, 237, 245, 1.0),
            pill_active_bg: rgba(37, 99, 235, 1.0),
            pill_active_fg: rgba(255, 255, 255, 1.0),
            divider: rgba(15, 23, 42, 0.09),
            calc_bg: rgba(232, 246, 240, 1.0),
            calc_accent: rgba(16, 148, 96, 1.0),
            preview_bg: rgba(244, 246, 250, 1.0),
            action_overlay_bg: rgba(255, 255, 255, 0.99),
            badge_recent: rgba(16, 148, 96, 1.0),
        }
    }
}
