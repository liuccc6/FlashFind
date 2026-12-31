//! Lightweight native file preview engine (WIC images, UTF-8/text snippets, folder tree, metadata).
//! Zero external image decoding crates — uses Windows built-in Imaging Component (WIC).

use crate::util::{format_relative_time, format_size, to_wide};
use flashfind_core::SearchResult;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

const GENERIC_READ_WIC: u32 = 0x8000_0000;

#[derive(Debug, Clone)]
pub enum PreviewContent {
    Image {
        width: u32,
        height: u32,
        orig_w: u32,
        orig_h: u32,
        pbgra: Vec<u8>,
    },
    Text {
        lines: Vec<String>,
        truncated: bool,
    },
    Folder {
        entries: Vec<(bool, String)>,
        total_shown: usize,
    },
    MetadataOnly,
}

#[derive(Debug, Clone)]
pub struct PreviewData {
    pub path: String,
    pub name: String,
    pub size_str: String,
    pub modified_str: String,
    pub kind_label: String,
    pub content: PreviewContent,
}

pub fn load_preview(item: &SearchResult) -> PreviewData {
    let ext = Path::new(&item.full_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let kind_label = if item.is_dir {
        "文件夹".to_string()
    } else if item.is_app_item {
        "本地应用".to_string()
    } else if !ext.is_empty() {
        format!("{} 文件", ext.to_uppercase())
    } else {
        "文件".to_string()
    };

    let size_str = if item.is_dir {
        "—".to_string()
    } else {
        format_size(item.size)
    };
    let modified_str = format_relative_time(item.modified_secs);

    let content = if item.is_dir {
        load_folder_preview(&item.full_path)
    } else if is_image_ext(&ext) {
        decode_image_wic(&item.full_path, 300, 260).unwrap_or(PreviewContent::MetadataOnly)
    } else if is_text_ext(&ext) && item.size < 20 * 1024 * 1024 {
        load_text_preview(&item.full_path).unwrap_or(PreviewContent::MetadataOnly)
    } else {
        PreviewContent::MetadataOnly
    };

    PreviewData {
        path: item.full_path.clone(),
        name: item.name.clone(),
        size_str,
        modified_str,
        kind_label,
        content,
    }
}

fn is_image_ext(ext: &str) -> bool {
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "bmp" | "gif" | "ico" | "tif" | "tiff" | "webp"
    )
}

fn is_text_ext(ext: &str) -> bool {
    matches!(
        ext,
        "txt"
            | "md"
            | "markdown"
            | "rs"
            | "py"
            | "js"
            | "ts"
            | "tsx"
            | "jsx"
            | "kt"
            | "java"
            | "c"
            | "cpp"
            | "h"
            | "hpp"
            | "cs"
            | "go"
            | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "xml"
            | "html"
            | "htm"
            | "css"
            | "csv"
            | "ini"
            | "cfg"
            | "conf"
            | "log"
            | "bat"
            | "cmd"
            | "ps1"
            | "sh"
            | "sql"
            | "gitignore"
            | "env"
    )
}

fn load_folder_preview(path: &str) -> PreviewContent {
    let Ok(rd) = std::fs::read_dir(path) else {
        return PreviewContent::MetadataOnly;
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in rd.flatten().take(40) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.path().is_dir() {
            dirs.push((true, name));
        } else {
            files.push((false, name));
        }
    }
    dirs.sort_by(|a, b| a.1.cmp(&b.1));
    files.sort_by(|a, b| a.1.cmp(&b.1));
    dirs.extend(files);
    dirs.truncate(24);
    let total_shown = dirs.len();
    PreviewContent::Folder {
        entries: dirs,
        total_shown,
    }
}

fn load_text_preview(path: &str) -> Option<PreviewContent> {
    let mut file = File::open(path).ok()?;
    let mut buf = vec![0u8; 8192];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);
    // Reject binary files containing NUL bytes
    if buf.iter().take(512).any(|&b| b == 0) {
        return None;
    }
    let text = String::from_utf8_lossy(&buf);
    let lines: Vec<String> = text
        .lines()
        .take(26)
        .map(|l| {
            let trimmed: String = l.chars().take(68).collect();
            trimmed
        })
        .collect();
    Some(PreviewContent::Text {
        lines,
        truncated: n >= 8192,
    })
}

fn decode_image_wic(path: &str, max_w: u32, max_h: u32) -> Option<PreviewContent> {
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let wide = to_wide(path);
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                windows::Win32::Foundation::GENERIC_ACCESS_RIGHTS(GENERIC_READ_WIC),
                WICDecodeMetadataCacheOnLoad,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut orig_w = 0u32;
        let mut orig_h = 0u32;
        frame.GetSize(&mut orig_w, &mut orig_h).ok()?;
        if orig_w == 0 || orig_h == 0 {
            return None;
        }

        let scale = (max_w as f32 / orig_w as f32)
            .min(max_h as f32 / orig_h as f32)
            .min(1.0);
        let dst_w = ((orig_w as f32 * scale).round() as u32).max(1);
        let dst_h = ((orig_h as f32 * scale).round() as u32).max(1);

        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&frame, dst_w, dst_h, WICBitmapInterpolationModeFant)
            .ok()?;

        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;

        let stride = dst_w * 4;
        let mut pbgra = vec![0u8; (stride * dst_h) as usize];
        converter.CopyPixels(std::ptr::null(), stride, &mut pbgra).ok()?;

        Some(PreviewContent::Image {
            width: dst_w,
            height: dst_h,
            orig_w,
            orig_h,
            pbgra,
        })
    }
}
