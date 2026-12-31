//! Hardware-accelerated Direct2D + DirectWrite renderer for FlashFind Windows.
//! Keeps resident VRAM/RAM ultra-low by bounding icon cache to 128 entries and
//! releasing all transient bitmaps immediately when the launcher window hides.

use crate::preview::{PreviewContent, PreviewData};
use crate::shell_ops::extract_icon_bgra;
use crate::ui::theme::Palette;
use crate::util::{format_relative_time, format_size, to_wide};
use flashfind_core::{CalcResult, SearchResult, SortMode};
use std::collections::{HashMap, VecDeque};
use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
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
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_RANGE, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

pub const BASE_WIDTH: f32 = 740.0;
pub const PREVIEW_EXTRA_WIDTH: f32 = 340.0;
pub const HEADER_HEIGHT: f32 = 62.0;
pub const PILL_BAR_HEIGHT: f32 = 38.0;
pub const HISTORY_BAR_HEIGHT: f32 = 34.0;
pub const ROW_HEIGHT: f32 = 52.0;
pub const CALC_ROW_HEIGHT: f32 = 54.0;
pub const STATUS_BAR_HEIGHT: f32 = 32.0;
pub const MAX_VISIBLE_ROWS: usize = 9;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterTab {
    All,
    Recent,
    Folders,
    Docs,
    Images,
    Apps,
}

impl FilterTab {
    pub const ALL_TABS: [FilterTab; 6] = [
        FilterTab::Recent,
        FilterTab::All,
        FilterTab::Folders,
        FilterTab::Docs,
        FilterTab::Images,
        FilterTab::Apps,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Recent => "最近保存",
            Self::All => "全部",
            Self::Folders => "文件夹",
            Self::Docs => "文档",
            Self::Images => "图片",
            Self::Apps => "应用",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ActionMenuItem {
    pub id: &'static str,
    pub label: String,
    pub shortcut: String,
    pub custom_idx: Option<usize>,
}

pub struct RenderView<'a> {
    pub palette: Palette,
    pub width: f32,
    pub height: f32,
    pub query_empty: bool,
    pub quick_switch_mode: bool,
    pub filter_tab: FilterTab,
    pub sort_mode: SortMode,
    pub show_preview: bool,
    pub autostart_enabled: bool,
    pub history_suggestions: &'a [String],
    pub calc: Option<&'a CalcResult>,
    pub results: &'a [SearchResult],
    pub selected: usize,
    pub hover_row: Option<usize>,
    pub scroll_offset: usize,
    pub action_menu_open: bool,
    pub action_items: &'a [ActionMenuItem],
    pub action_selected: usize,
    pub preview: Option<&'a PreviewData>,
    pub status_left: &'a str,
    pub status_right: &'a str,
    pub toast_msg: Option<&'a str>,
}

#[derive(Clone, Copy)]
pub struct PillHitBox {
    pub tab: FilterTab,
    pub rect: D2D_RECT_F,
}

#[derive(Clone)]
pub struct HistoryHitBox {
    pub query: String,
    pub rect: D2D_RECT_F,
}

pub struct Renderer {
    factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    rt: Option<ID2D1HwndRenderTarget>,
    fmt_name: IDWriteTextFormat,
    fmt_path: IDWriteTextFormat,
    fmt_meta: IDWriteTextFormat,
    fmt_meta_right: IDWriteTextFormat,
    fmt_pill: IDWriteTextFormat,
    fmt_calc: IDWriteTextFormat,
    fmt_code: IDWriteTextFormat,
    icon_cache: HashMap<String, ID2D1Bitmap>,
    icon_lru: VecDeque<String>,
    preview_bitmap: Option<(String, ID2D1Bitmap)>,
    pub pill_hitboxes: Vec<PillHitBox>,
    pub history_hitboxes: Vec<HistoryHitBox>,
    pub autostart_btn_rect: D2D_RECT_F,
    pub about_btn_rect: D2D_RECT_F,
    pub sort_btn_rect: D2D_RECT_F,
    pub preview_btn_rect: D2D_RECT_F,
}

impl Renderer {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("D2D1CreateFactory: {e}"))?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory: {e}"))?;

            let fmt_name = create_text_format(&dwrite, "Microsoft YaHei UI", 14.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let fmt_path = create_text_format(&dwrite, "Microsoft YaHei UI", 11.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let fmt_meta = create_text_format(&dwrite, "Microsoft YaHei UI", 11.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let fmt_meta_right = create_text_format(&dwrite, "Microsoft YaHei UI", 11.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING)?;
            let fmt_pill = create_text_format(&dwrite, "Microsoft YaHei UI", 12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?;
            let fmt_calc = create_text_format(&dwrite, "Segoe UI", 20.0, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let fmt_code = create_text_format(&dwrite, "Consolas", 11.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let _ = fmt_code.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);

            Ok(Self {
                factory,
                dwrite,
                rt: None,
                fmt_name,
                fmt_path,
                fmt_meta,
                fmt_meta_right,
                fmt_pill,
                fmt_calc,
                fmt_code,
                icon_cache: HashMap::new(),
                icon_lru: VecDeque::new(),
                preview_bitmap: None,
                pill_hitboxes: Vec::new(),
                history_hitboxes: Vec::new(),
                autostart_btn_rect: D2D_RECT_F::default(),
                about_btn_rect: D2D_RECT_F::default(),
                sort_btn_rect: D2D_RECT_F::default(),
                preview_btn_rect: D2D_RECT_F::default(),
            })
        }
    }

    /// Releases cached bitmaps when window is hidden so resident RAM stays tiny.
    pub fn release_transient_caches(&mut self) {
        self.preview_bitmap = None;
        if self.icon_cache.len() > 32 {
            self.icon_cache.clear();
            self.icon_lru.clear();
        }
    }

    fn ensure_target(&mut self, hwnd: HWND, px_w: u32, px_h: u32) -> Option<ID2D1HwndRenderTarget> {
        unsafe {
            if let Some(rt) = &self.rt {
                let _ = rt.Resize(&D2D_SIZE_U {
                    width: px_w.max(1),
                    height: px_h.max(1),
                });
                return Some(rt.clone());
            }
            let props = D2D1_RENDER_TARGET_PROPERTIES::default();
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U {
                    width: px_w.max(1),
                    height: px_h.max(1),
                },
                ..Default::default()
            };
            let rt = self.factory.CreateHwndRenderTarget(&props, &hwnd_props).ok()?;
            self.rt = Some(rt.clone());
            Some(rt)
        }
    }

    pub fn render(&mut self, hwnd: HWND, px_w: u32, px_h: u32, view: &RenderView<'_>) {
        let Some(rt) = self.ensure_target(hwnd, px_w, px_h) else {
            return;
        };
        let p = view.palette;
        let list_width = if view.show_preview {
            BASE_WIDTH
        } else {
            view.width
        };

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&p.window_bg));

            // 1. Subtle outer border
            if let Ok(border_br) = rt.CreateSolidColorBrush(&p.window_border, None) {
                let r = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 0.5,
                        top: 0.5,
                        right: view.width - 0.5,
                        bottom: view.height - 0.5,
                    },
                    radiusX: 10.0,
                    radiusY: 10.0,
                };
                rt.DrawRoundedRectangle(&r, &border_br, 1.0, None);
            }

            // 2. Top Search Header background box
            if let Ok(in_br) = rt.CreateSolidColorBrush(&p.input_bg, None) {
                let box_r = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 14.0,
                        top: 10.0,
                        right: view.width - 14.0,
                        bottom: HEADER_HEIGHT - 8.0,
                    },
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                rt.FillRoundedRectangle(&box_r, &in_br);
            }

            // Left lightning/search icon badge
            if let Ok(acc_br) = rt.CreateSolidColorBrush(&p.accent, None) {
                let glyph = if view.quick_switch_mode { "📂" } else { "⚡" };
                draw_text(&rt, glyph, &self.fmt_calc, D2D_RECT_F { left: 22.0, top: 12.0, right: 52.0, bottom: HEADER_HEIGHT - 10.0 }, &acc_br);
            }

            // Right header interactive pills: [开机自启] + [联系/关于]
            self.about_btn_rect = D2D_RECT_F {
                left: view.width - 102.0,
                top: 19.0,
                right: view.width - 22.0,
                bottom: HEADER_HEIGHT - 17.0,
            };
            self.autostart_btn_rect = D2D_RECT_F {
                left: self.about_btn_rect.left - 88.0,
                top: 19.0,
                right: self.about_btn_rect.left - 6.0,
                bottom: HEADER_HEIGHT - 17.0,
            };

            if let (Ok(soft_br), Ok(acc_br), Ok(rec_br), Ok(pill_bg_br), Ok(sec_br)) = (
                rt.CreateSolidColorBrush(&p.accent_soft, None),
                rt.CreateSolidColorBrush(&p.accent, None),
                rt.CreateSolidColorBrush(&p.badge_recent, None),
                rt.CreateSolidColorBrush(&p.pill_bg, None),
                rt.CreateSolidColorBrush(&p.text_secondary, None),
            ) {
                let auto_bg = if view.autostart_enabled { &soft_br } else { &pill_bg_br };
                let auto_fg = if view.autostart_enabled { &rec_br } else { &sec_br };
                let auto_txt = if view.autostart_enabled { "✓ 已自启" } else { "开机自启" };
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: self.autostart_btn_rect, radiusX: 10.0, radiusY: 10.0 },
                    auto_bg,
                );
                draw_text(&rt, auto_txt, &self.fmt_pill, self.autostart_btn_rect, auto_fg);

                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: self.about_btn_rect, radiusX: 10.0, radiusY: 10.0 },
                    &soft_br,
                );
                draw_text(&rt, "💬 联系/关于", &self.fmt_pill, self.about_btn_rect, &acc_br);
            }

            // 3. Filter Pills Strip
            let pill_top = HEADER_HEIGHT + 2.0;
            self.pill_hitboxes.clear();
            let mut px = 14.0f32;
            let pill_br = rt.CreateSolidColorBrush(&p.pill_bg, None).ok();
            let pill_act_br = rt.CreateSolidColorBrush(&p.pill_active_bg, None).ok();
            let pill_fg_br = rt.CreateSolidColorBrush(&p.text_secondary, None).ok();
            let pill_act_fg_br = rt.CreateSolidColorBrush(&p.pill_active_fg, None).ok();

            for tab in FilterTab::ALL_TABS {
                let lbl = tab.label();
                let w = (lbl.chars().count() as f32 * 13.5 + 22.0).max(52.0);
                let rect = D2D_RECT_F {
                    left: px,
                    top: pill_top + 4.0,
                    right: px + w,
                    bottom: pill_top + PILL_BAR_HEIGHT - 6.0,
                };
                self.pill_hitboxes.push(PillHitBox { tab, rect });
                let active = view.filter_tab == tab;
                if let Some(bg) = if active { &pill_act_br } else { &pill_br } {
                    rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: 12.0, radiusY: 12.0 }, bg);
                }
                if let Some(fg) = if active { &pill_act_fg_br } else { &pill_fg_br } {
                    draw_text(&rt, lbl, &self.fmt_pill, rect, fg);
                }
                px += w + 6.0;
            }

            // Sort toggle & Preview toggle buttons on right of pill bar
            let sort_lbl = match view.sort_mode {
                SortMode::Smart => "排序:智能",
                SortMode::ModifiedDesc => "排序:时间↓",
                SortMode::SizeDesc => "排序:大小↓",
                SortMode::NameAsc => "排序:名称",
            };
            self.preview_btn_rect = D2D_RECT_F {
                left: list_width - 96.0,
                top: pill_top + 4.0,
                right: list_width - 14.0,
                bottom: pill_top + PILL_BAR_HEIGHT - 6.0,
            };
            self.sort_btn_rect = D2D_RECT_F {
                left: self.preview_btn_rect.left - 88.0,
                top: pill_top + 4.0,
                right: self.preview_btn_rect.left - 6.0,
                bottom: pill_top + PILL_BAR_HEIGHT - 6.0,
            };
            if let (Some(bg), Some(fg)) = (&pill_br, &pill_fg_br) {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: self.sort_btn_rect, radiusX: 10.0, radiusY: 10.0 },
                    bg,
                );
                draw_text(&rt, sort_lbl, &self.fmt_pill, self.sort_btn_rect, fg);
            }
            if let (Some(bg), Some(fg)) = (
                if view.show_preview { &pill_act_br } else { &pill_br },
                if view.show_preview { &pill_act_fg_br } else { &pill_fg_br },
            ) {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: self.preview_btn_rect, radiusX: 10.0, radiusY: 10.0 },
                    bg,
                );
                draw_text(&rt, "预览 Alt+P", &self.fmt_pill, self.preview_btn_rect, fg);
            }

            // Divider below pill bar
            let mut y = HEADER_HEIGHT + PILL_BAR_HEIGHT + 2.0;

            // 3b. Search History Autocomplete / Recent Search Chips Strip
            self.history_hitboxes.clear();
            if !view.history_suggestions.is_empty() {
                let hist_top = y + 2.0;
                let hist_bot = hist_top + HISTORY_BAR_HEIGHT - 6.0;
                let label_text = if view.query_empty { "🕒 最近搜索" } else { "🕒 历史联想" };
                if let Ok(mbr) = rt.CreateSolidColorBrush(&p.text_muted, None) {
                    draw_text(
                        &rt,
                        label_text,
                        &self.fmt_meta,
                        D2D_RECT_F { left: 14.0, top: hist_top, right: 98.0, bottom: hist_bot },
                        &mbr,
                    );
                }
                let mut hx = 100.0f32;
                let soft_br = rt.CreateSolidColorBrush(&p.accent_soft, None).ok();
                let acc_br = rt.CreateSolidColorBrush(&p.accent, None).ok();
                for (hi, hq) in view.history_suggestions.iter().enumerate() {
                    let chip_text = if !view.query_empty && hi == 0 {
                        format!("{hq}  [Tab]")
                    } else {
                        hq.clone()
                    };
                    let est_w = (chip_text.chars().count() as f32 * 9.5 + 22.0).clamp(58.0, 220.0);
                    if hx + est_w > list_width - 14.0 {
                        break;
                    }
                    let rect = D2D_RECT_F {
                        left: hx,
                        top: hist_top + 1.0,
                        right: hx + est_w,
                        bottom: hist_bot - 1.0,
                    };
                    self.history_hitboxes.push(HistoryHitBox {
                        query: hq.clone(),
                        rect,
                    });
                    if let Some(bg) = if hi == 0 && !view.query_empty { &soft_br } else { &pill_br } {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect, radiusX: 10.0, radiusY: 10.0 },
                            bg,
                        );
                    }
                    if let Some(fg) = if hi == 0 && !view.query_empty { &acc_br } else { &pill_fg_br } {
                        draw_text(&rt, &chip_text, &self.fmt_pill, rect, fg);
                    }
                    hx += est_w + 6.0;
                }
                y += HISTORY_BAR_HEIGHT;
            }

            if let Ok(div_br) = rt.CreateSolidColorBrush(&p.divider, None) {
                rt.DrawLine(
                    D2D_POINT_2F { x: 14.0, y },
                    D2D_POINT_2F { x: view.width - 14.0, y },
                    &div_br,
                    1.0,
                    None,
                );
            }
            y += 6.0;

            // 4. Optional Calculator Result Card
            if let Some(calc) = view.calc {
                let card_rect = D2D_RECT_F {
                    left: 14.0,
                    top: y,
                    right: list_width - 14.0,
                    bottom: y + CALC_ROW_HEIGHT - 4.0,
                };
                if let Ok(cbg) = rt.CreateSolidColorBrush(&p.calc_bg, None) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT { rect: card_rect, radiusX: 8.0, radiusY: 8.0 },
                        &cbg,
                    );
                }
                if let Ok(cacc) = rt.CreateSolidColorBrush(&p.calc_accent, None) {
                    let ans = if let Some(h) = &calc.hex_repr {
                        format!("= {}   ({})", calc.formatted, h)
                    } else {
                        format!("= {}", calc.formatted)
                    };
                    draw_text(
                        &rt,
                        &ans,
                        &self.fmt_calc,
                        D2D_RECT_F {
                            left: card_rect.left + 14.0,
                            top: card_rect.top + 2.0,
                            right: card_rect.right - 130.0,
                            bottom: card_rect.bottom - 2.0,
                        },
                        &cacc,
                    );
                }
                if let Ok(sec_br) = rt.CreateSolidColorBrush(&p.text_secondary, None) {
                    draw_text(
                        &rt,
                        "Enter 复制结果",
                        &self.fmt_meta_right,
                        D2D_RECT_F {
                            left: card_rect.right - 130.0,
                            top: card_rect.top,
                            right: card_rect.right - 14.0,
                            bottom: card_rect.bottom,
                        },
                        &sec_br,
                    );
                }
                y += CALC_ROW_HEIGHT + 2.0;
            }

            // 5. Results List
            let list_bottom = view.height - STATUS_BAR_HEIGHT - 4.0;
            let primary_br = rt.CreateSolidColorBrush(&p.text_primary, None).ok();
            let secondary_br = rt.CreateSolidColorBrush(&p.text_secondary, None).ok();
            let muted_br = rt.CreateSolidColorBrush(&p.text_muted, None).ok();
            let accent_br = rt.CreateSolidColorBrush(&p.accent, None).ok();
            let sel_br = rt.CreateSolidColorBrush(&p.row_selected, None).ok();
            let hover_br = rt.CreateSolidColorBrush(&p.row_hover, None).ok();
            let recent_br = rt.CreateSolidColorBrush(&p.badge_recent, None).ok();

            if view.results.is_empty() && view.calc.is_none() {
                if let Some(mbr) = &muted_br {
                    draw_text(
                        &rt,
                        "未找到匹配文件 · 试试拼音首字母、空格多词或切换上方分类",
                        &self.fmt_name,
                        D2D_RECT_F {
                            left: 24.0,
                            top: y + 36.0,
                            right: list_width - 24.0,
                            bottom: y + 76.0,
                        },
                        mbr,
                    );
                }
            } else {
                for (vis_i, item) in view
                    .results
                    .iter()
                    .skip(view.scroll_offset)
                    .take(MAX_VISIBLE_ROWS)
                    .enumerate()
                {
                    let real_idx = view.scroll_offset + vis_i;
                    let row_top = y + vis_i as f32 * ROW_HEIGHT;
                    let row_bot = row_top + ROW_HEIGHT - 2.0;
                    if row_bot > list_bottom {
                        break;
                    }

                    let row_rect = D2D_RECT_F {
                        left: 10.0,
                        top: row_top,
                        right: list_width - 10.0,
                        bottom: row_bot,
                    };

                    if real_idx == view.selected {
                        if let Some(sb) = &sel_br {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect: row_rect, radiusX: 7.0, radiusY: 7.0 },
                                sb,
                            );
                        }
                        if let Some(ab) = &accent_br {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: row_rect.left + 2.0,
                                        top: row_rect.top + 10.0,
                                        right: row_rect.left + 5.0,
                                        bottom: row_rect.bottom - 10.0,
                                    },
                                    radiusX: 1.5,
                                    radiusY: 1.5,
                                },
                                ab,
                            );
                        }
                    } else if view.hover_row == Some(real_idx) {
                        if let Some(hb) = &hover_br {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect: row_rect, radiusX: 7.0, radiusY: 7.0 },
                                hb,
                            );
                        }
                    }

                    // Native File Icon (cached)
                    if let Some(bmp) = self.get_or_load_icon(&rt, &item.full_path, item.is_dir) {
                        let icon_rect = D2D_RECT_F {
                            left: row_rect.left + 12.0,
                            top: row_rect.top + 10.0,
                            right: row_rect.left + 42.0,
                            bottom: row_rect.top + 40.0,
                        };
                        rt.DrawBitmap(
                            &bmp,
                            Some(&icon_rect),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }

                    // Filename with highlighted match characters via DirectWrite TextLayout
                    let text_left = row_rect.left + 52.0;
                    let meta_left = row_rect.right - 150.0;
                    if let (Some(pbr), Some(abr)) = (&primary_br, &accent_br) {
                        self.draw_highlighted_name(
                            &rt,
                            &item.name,
                            &item.match_indices,
                            D2D_RECT_F {
                                left: text_left,
                                top: row_rect.top + 5.0,
                                right: meta_left - 8.0,
                                bottom: row_rect.top + 27.0,
                            },
                            pbr,
                            abr,
                        );
                    }

                    // Parent directory path
                    if let Some(sbr) = &secondary_br {
                        let sub = if item.is_app_item {
                            format!("应用 · {}", item.parent_dir)
                        } else {
                            item.parent_dir.clone()
                        };
                        draw_text(
                            &rt,
                            &sub,
                            &self.fmt_path,
                            D2D_RECT_F {
                                left: text_left,
                                top: row_rect.top + 27.0,
                                right: meta_left - 8.0,
                                bottom: row_rect.bottom - 4.0,
                            },
                            sbr,
                        );
                    }

                    // Right-side Relative Time & Size
                    let rel_time = format_relative_time(item.modified_secs);
                    let time_br = if rel_time == "刚刚" || rel_time.ends_with("分钟前") {
                        recent_br.as_ref().or(secondary_br.as_ref())
                    } else {
                        secondary_br.as_ref()
                    };
                    if let Some(tbr) = time_br {
                        draw_text(
                            &rt,
                            &rel_time,
                            &self.fmt_meta_right,
                            D2D_RECT_F {
                                left: meta_left,
                                top: row_rect.top + 6.0,
                                right: row_rect.right - 12.0,
                                bottom: row_rect.top + 26.0,
                            },
                            tbr,
                        );
                    }
                    if let Some(mbr) = &muted_br {
                        let sz = if item.is_dir {
                            "文件夹".to_string()
                        } else if item.is_app_item {
                            "应用".to_string()
                        } else {
                            format_size(item.size)
                        };
                        draw_text(
                            &rt,
                            &sz,
                            &self.fmt_meta_right,
                            D2D_RECT_F {
                                left: meta_left,
                                top: row_rect.top + 27.0,
                                right: row_rect.right - 12.0,
                                bottom: row_rect.bottom - 4.0,
                            },
                            mbr,
                        );
                    }
                }
            }

            // 6. Optional Split Preview Pane on the Right
            if view.show_preview {
                let pane_rect = D2D_RECT_F {
                    left: BASE_WIDTH,
                    top: HEADER_HEIGHT + PILL_BAR_HEIGHT + 2.0,
                    right: view.width - 1.0,
                    bottom: view.height - STATUS_BAR_HEIGHT,
                };
                if let Ok(pbg) = rt.CreateSolidColorBrush(&p.preview_bg, None) {
                    rt.FillRectangle(&pane_rect, &pbg);
                }
                if let Ok(div_br) = rt.CreateSolidColorBrush(&p.divider, None) {
                    rt.DrawLine(
                        D2D_POINT_2F { x: BASE_WIDTH, y: pane_rect.top },
                        D2D_POINT_2F { x: BASE_WIDTH, y: pane_rect.bottom },
                        &div_br,
                        1.0,
                        None,
                    );
                }
                if let Some(prev) = view.preview {
                    self.draw_preview_pane(&rt, pane_rect, prev, &p);
                }
            }

            // 7. Action Menu Overlay (Listary `→` / `Tab` / Right-Click)
            if view.action_menu_open && !view.action_items.is_empty() {
                let menu_w = 270.0;
                let item_h = 34.0;
                let menu_h = (view.action_items.len() as f32 * item_h + 42.0).min(list_bottom - y);
                let menu_rect = D2D_RECT_F {
                    left: list_width - menu_w - 16.0,
                    top: y + 6.0,
                    right: list_width - 16.0,
                    bottom: y + 6.0 + menu_h,
                };
                if let Ok(mbg) = rt.CreateSolidColorBrush(&p.action_overlay_bg, None) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT { rect: menu_rect, radiusX: 9.0, radiusY: 9.0 },
                        &mbg,
                    );
                }
                if let Ok(mbd) = rt.CreateSolidColorBrush(&p.window_border, None) {
                    rt.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT { rect: menu_rect, radiusX: 9.0, radiusY: 9.0 },
                        &mbd,
                        1.2,
                        None,
                    );
                }
                if let Some(abr) = &accent_br {
                    draw_text(
                        &rt,
                        "⚡ 动作菜单 (← 返回)",
                        &self.fmt_meta,
                        D2D_RECT_F {
                            left: menu_rect.left + 12.0,
                            top: menu_rect.top + 6.0,
                            right: menu_rect.right - 12.0,
                            bottom: menu_rect.top + 30.0,
                        },
                        abr,
                    );
                }
                for (i, act) in view.action_items.iter().enumerate() {
                    let top = menu_rect.top + 34.0 + i as f32 * item_h;
                    if top + item_h > menu_rect.bottom {
                        break;
                    }
                    let ir = D2D_RECT_F {
                        left: menu_rect.left + 6.0,
                        top,
                        right: menu_rect.right - 6.0,
                        bottom: top + item_h - 2.0,
                    };
                    if i == view.action_selected {
                        if let Some(sb) = &sel_br {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect: ir, radiusX: 6.0, radiusY: 6.0 },
                                sb,
                            );
                        }
                    }
                    if let Some(pbr) = &primary_br {
                        draw_text(
                            &rt,
                            &act.label,
                            &self.fmt_meta,
                            D2D_RECT_F {
                                left: ir.left + 10.0,
                                top: ir.top,
                                right: ir.right - 56.0,
                                bottom: ir.bottom,
                            },
                            pbr,
                        );
                    }
                    if let Some(mbr) = &muted_br {
                        draw_text(
                            &rt,
                            &act.shortcut,
                            &self.fmt_meta_right,
                            D2D_RECT_F {
                                left: ir.right - 56.0,
                                top: ir.top,
                                right: ir.right - 10.0,
                                bottom: ir.bottom,
                            },
                            mbr,
                        );
                    }
                }
            }

            // 8. Bottom Status Bar
            let sb_top = view.height - STATUS_BAR_HEIGHT;
            if let Ok(div_br) = rt.CreateSolidColorBrush(&p.divider, None) {
                rt.DrawLine(
                    D2D_POINT_2F { x: 12.0, y: sb_top },
                    D2D_POINT_2F { x: view.width - 12.0, y: sb_top },
                    &div_br,
                    1.0,
                    None,
                );
            }
            if let Some(toast) = view.toast_msg {
                if let Some(rbr) = &recent_br {
                    draw_text(
                        &rt,
                        toast,
                        &self.fmt_meta,
                        D2D_RECT_F {
                            left: 16.0,
                            top: sb_top,
                            right: view.width - 16.0,
                            bottom: view.height,
                        },
                        rbr,
                    );
                }
            } else {
                if let Some(mbr) = &muted_br {
                    draw_text(
                        &rt,
                        view.status_left,
                        &self.fmt_meta,
                        D2D_RECT_F {
                            left: 16.0,
                            top: sb_top,
                            right: view.width * 0.56,
                            bottom: view.height,
                        },
                        mbr,
                    );
                    draw_text(
                        &rt,
                        view.status_right,
                        &self.fmt_meta_right,
                        D2D_RECT_F {
                            left: view.width * 0.50,
                            top: sb_top,
                            right: view.width - 16.0,
                            bottom: view.height,
                        },
                        mbr,
                    );
                }
            }

            if rt.EndDraw(None, None).is_err() {
                // Device lost: recreate on next paint
                self.rt = None;
                self.icon_cache.clear();
                self.icon_lru.clear();
                self.preview_bitmap = None;
            }
        }
    }

    unsafe fn draw_highlighted_name(
        &self,
        rt: &ID2D1HwndRenderTarget,
        name: &str,
        match_indices: &[u16],
        rect: D2D_RECT_F,
        base_brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
        accent_brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    ) {
        let wide: Vec<u16> = name.encode_utf16().collect();
        let w = (rect.right - rect.left).max(20.0);
        let h = (rect.bottom - rect.top).max(16.0);
        let Ok(layout) = self.dwrite.CreateTextLayout(&wide, &self.fmt_name, w, h) else {
            return;
        };

        if !match_indices.is_empty() {
            // Map Unicode scalar index -> UTF-16 code unit offset for exact DirectWrite highlighting
            let mut char_to_u16: Vec<(u32, u32)> = Vec::with_capacity(wide.len());
            let mut u16_pos = 0u32;
            for ch in name.chars() {
                let len16 = ch.len_utf16() as u32;
                char_to_u16.push((u16_pos, len16));
                u16_pos += len16;
            }
            for &ci in match_indices {
                if let Some(&(pos, len)) = char_to_u16.get(ci as usize) {
                    let range = DWRITE_TEXT_RANGE {
                        startPosition: pos,
                        length: len,
                    };
                    let _ = layout.SetDrawingEffect(accent_brush, range);
                    let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range);
                }
            }
        }

        rt.DrawTextLayout(
            D2D_POINT_2F { x: rect.left, y: rect.top },
            &layout,
            base_brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
        );
    }

    unsafe fn draw_preview_pane(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        pane: D2D_RECT_F,
        prev: &PreviewData,
        p: &Palette,
    ) {
        let Ok(primary_br) = rt.CreateSolidColorBrush(&p.text_primary, None) else { return };
        let Ok(secondary_br) = rt.CreateSolidColorBrush(&p.text_secondary, None) else { return };
        let Ok(muted_br) = rt.CreateSolidColorBrush(&p.text_muted, None) else { return };

        let pad = 14.0;
        let inner_left = pane.left + pad;
        let inner_right = pane.right - pad;
        let mut cy = pane.top + 12.0;

        draw_text(
            rt,
            &prev.name,
            &self.fmt_name,
            D2D_RECT_F { left: inner_left, top: cy, right: inner_right, bottom: cy + 24.0 },
            &primary_br,
        );
        cy += 24.0;
        let meta_line = format!("{}  ·  {}  ·  {}", prev.kind_label, prev.size_str, prev.modified_str);
        draw_text(
            rt,
            &meta_line,
            &self.fmt_path,
            D2D_RECT_F { left: inner_left, top: cy, right: inner_right, bottom: cy + 18.0 },
            &secondary_br,
        );
        cy += 26.0;

        let content_bottom = pane.bottom - 48.0;
        match &prev.content {
            PreviewContent::Image { width, height, orig_w, orig_h, pbgra } => {
                let need_create = self
                    .preview_bitmap
                    .as_ref()
                    .map(|(path, _)| path != &prev.path)
                    .unwrap_or(true);
                if need_create {
                    let bp = D2D1_BITMAP_PROPERTIES {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                    };
                    if let Ok(bmp) = rt.CreateBitmap(
                        D2D_SIZE_U { width: *width, height: *height },
                        Some(pbgra.as_ptr() as *const _),
                        width * 4,
                        &bp,
                    ) {
                        self.preview_bitmap = Some((prev.path.clone(), bmp));
                    }
                }
                if let Some((_, bmp)) = &self.preview_bitmap {
                    let avail_w = (inner_right - inner_left).max(40.0);
                    let avail_h = (content_bottom - cy - 22.0).max(40.0);
                    let scale = (avail_w / *width as f32).min(avail_h / *height as f32).min(1.0);
                    let dw = *width as f32 * scale;
                    let dh = *height as f32 * scale;
                    let dx = inner_left + (avail_w - dw) * 0.5;
                    let dy = cy + (avail_h - dh) * 0.5;
                    rt.DrawBitmap(
                        bmp,
                        Some(&D2D_RECT_F { left: dx, top: dy, right: dx + dw, bottom: dy + dh }),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                    draw_text(
                        rt,
                        &format!("分辨率: {orig_w} × {orig_h}"),
                        &self.fmt_path,
                        D2D_RECT_F { left: inner_left, top: content_bottom - 18.0, right: inner_right, bottom: content_bottom },
                        &muted_br,
                    );
                }
            }
            PreviewContent::Text { lines, truncated } => {
                let mut text = lines.join("\n");
                if *truncated {
                    text.push_str("\n… (仅预览前 8 KB)");
                }
                draw_text(
                    rt,
                    &text,
                    &self.fmt_code,
                    D2D_RECT_F { left: inner_left, top: cy, right: inner_right, bottom: content_bottom },
                    &secondary_br,
                );
            }
            PreviewContent::Folder { entries, total_shown } => {
                let mut text = String::new();
                for (is_d, name) in entries {
                    text.push_str(if *is_d { "📁 " } else { "📄 " });
                    text.push_str(name);
                    text.push('\n');
                }
                if *total_shown == 0 {
                    text.push_str("（空文件夹）");
                }
                draw_text(
                    rt,
                    &text,
                    &self.fmt_code,
                    D2D_RECT_F { left: inner_left, top: cy, right: inner_right, bottom: content_bottom },
                    &secondary_br,
                );
            }
            PreviewContent::MetadataOnly => {
                draw_text(
                    rt,
                    "按 Enter 用系统默认程序打开\n按 → 或 Tab 呼出动作菜单\n按 Ctrl+C 直接复制文件",
                    &self.fmt_code,
                    D2D_RECT_F { left: inner_left, top: cy + 20.0, right: inner_right, bottom: content_bottom },
                    &muted_br,
                );
            }
        }

        // Bottom full path footer inside preview pane
        draw_text(
            rt,
            &prev.path,
            &self.fmt_path,
            D2D_RECT_F {
                left: inner_left,
                top: pane.bottom - 38.0,
                right: inner_right,
                bottom: pane.bottom - 10.0,
            },
            &muted_br,
        );
    }

    unsafe fn get_or_load_icon(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        path: &str,
        is_dir: bool,
    ) -> Option<ID2D1Bitmap> {
        let key = if is_dir {
            "::dir::".to_string()
        } else {
            let lower = path.to_ascii_lowercase();
            if lower.ends_with(".exe") || lower.ends_with(".lnk") || lower.ends_with(".ico") {
                lower
            } else {
                std::path::Path::new(&lower)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| format!(".{e}"))
                    .unwrap_or_else(|| "::file::".to_string())
            }
        };

        if let Some(bmp) = self.icon_cache.get(&key) {
            return Some(bmp.clone());
        }

        let (w, h, pixels) = extract_icon_bgra(path, is_dir)?;
        let bp = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let bmp = rt
            .CreateBitmap(
                D2D_SIZE_U { width: w, height: h },
                Some(pixels.as_ptr() as *const _),
                w * 4,
                &bp,
            )
            .ok()?;

        // Strict LRU cap of 128 icons for minimal RAM
        if self.icon_cache.len() >= 128 {
            if let Some(oldest) = self.icon_lru.pop_front() {
                self.icon_cache.remove(&oldest);
            }
        }
        self.icon_lru.push_back(key.clone());
        self.icon_cache.insert(key, bmp.clone());
        Some(bmp)
    }
}

unsafe fn create_text_format(
    dwrite: &IDWriteFactory,
    font_name: &str,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat, String> {
    let f = to_wide(font_name);
    let loc = to_wide("zh-CN");
    let fmt = dwrite
        .CreateTextFormat(
            PCWSTR(f.as_ptr()),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            PCWSTR(loc.as_ptr()),
        )
        .map_err(|e| format!("CreateTextFormat: {e}"))?;
    let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    let _ = fmt.SetTextAlignment(align);
    let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    let trimming = DWRITE_TRIMMING {
        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
        delimiter: 0,
        delimiterCount: 0,
    };
    if let Ok(ellipsis) = dwrite.CreateEllipsisTrimmingSign(&fmt) {
        let _ = fmt.SetTrimming(&trimming, &ellipsis);
    }
    Ok(fmt)
}

unsafe fn draw_text(
    rt: &ID2D1HwndRenderTarget,
    text: &str,
    fmt: &IDWriteTextFormat,
    rect: D2D_RECT_F,
    brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
) {
    let wide: Vec<u16> = text.encode_utf16().collect();
    rt.DrawText(
        &wide,
        fmt,
        &rect,
        brush,
        D2D1_DRAW_TEXT_OPTIONS_CLIP,
        DWRITE_MEASURING_MODE_NATURAL,
    );
}
