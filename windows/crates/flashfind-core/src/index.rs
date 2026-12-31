//! Ultra-low-memory Arena + 20-byte FileEntry search index.
//!
//! Memory budget for 1,000,000 files:
//!   - `entries`: 1,000,000 * 20 bytes = 20.0 MB
//!   - `names` (UTF-8 filenames only, no repeated parent paths): ~22.0 MB
//!   - Total resident index ~42 MB (zero per-file heap allocations!).

use crate::frecency::FrecencyStore;
use crate::pinyin_match::{contains_cjk, match_name_or_pinyin, match_score_only};
use crate::query::{
    parse_query_with_mode, NameMatcher, QueryBranch, SizeFilter, TimeFilter,
};
use rayon::prelude::*;
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

pub const NO_PARENT: u32 = u32::MAX;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCategory {
    Other = 0,
    Document = 1,
    Image = 2,
    Video = 3,
    Audio = 4,
    Archive = 5,
    App = 6,
    Code = 7,
}

impl FileCategory {
    #[inline]
    pub fn from_u8(v: u8) -> Self {
        match v & 0x7 {
            1 => Self::Document,
            2 => Self::Image,
            3 => Self::Video,
            4 => Self::Audio,
            5 => Self::Archive,
            6 => Self::App,
            7 => Self::Code,
            _ => Self::Other,
        }
    }

    pub fn from_extension(ext_lower: &str) -> Self {
        match ext_lower {
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "rtf"
            | "csv" | "wps" | "et" | "dps" | "epub" | "odt" | "ods" => Self::Document,
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "ico" | "heic" | "tif"
            | "tiff" | "psd" | "avif" => Self::Image,
            "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm" | "m4v" | "m2ts" | "rmvb"
            | "3gp" => Self::Video,
            "mp3" | "flac" | "wav" | "aac" | "ogg" | "m4a" | "wma" | "opus" => Self::Audio,
            "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" | "cab" => {
                Self::Archive
            }
            "exe" | "lnk" | "msi" | "bat" | "cmd" | "ps1" | "appref-ms" | "msc" => Self::App,
            "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "kt" | "java" | "c" | "cpp" | "cc"
            | "h" | "hpp" | "cs" | "go" | "html" | "htm" | "css" | "json" | "toml" | "yaml"
            | "yml" | "xml" | "sql" | "sh" | "gradle" => Self::Code,
            _ => Self::Other,
        }
    }
}

pub struct EntryFlags;
impl EntryFlags {
    pub const IS_DIR: u16 = 1 << 0;
    pub const HIDDEN: u16 = 1 << 1;
    pub const SYSTEM: u16 = 1 << 2;
    pub const HAS_CJK: u16 = 1 << 3;
    pub const IS_NOISE: u16 = 1 << 4;
    pub const DELETED: u16 = 1 << 5;
    pub const LARGE_SIZE: u16 = 1 << 6;
    pub const IS_APP_ITEM: u16 = 1 << 7;

    #[inline]
    pub fn pack(
        base_flags: u16,
        volume_idx: u8,
        category: FileCategory,
    ) -> u16 {
        (base_flags & 0x00FF)
            | (((volume_idx as u16) & 0x1F) << 8)
            | (((category as u16) & 0x07) << 13)
    }
}

/// Strictly 20 bytes per indexed file/directory (4-byte alignment, zero heap overhead).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FileEntry {
    pub parent_idx: u32,
    pub name_offset: u32,
    pub modified_secs: u32,
    pub size_lo: u32,
    pub name_len: u16,
    pub flags: u16,
}

impl FileEntry {
    #[inline]
    pub fn is_dir(&self) -> bool {
        (self.flags & EntryFlags::IS_DIR) != 0
    }

    #[inline]
    pub fn is_deleted(&self) -> bool {
        (self.flags & EntryFlags::DELETED) != 0
    }

    #[inline]
    pub fn is_noise(&self) -> bool {
        (self.flags & EntryFlags::IS_NOISE) != 0
    }

    #[inline]
    pub fn is_hidden_or_system(&self) -> bool {
        (self.flags & (EntryFlags::HIDDEN | EntryFlags::SYSTEM)) != 0
    }

    #[inline]
    pub fn has_cjk(&self) -> bool {
        (self.flags & EntryFlags::HAS_CJK) != 0
    }

    #[inline]
    pub fn is_app_item(&self) -> bool {
        (self.flags & EntryFlags::IS_APP_ITEM) != 0
    }

    #[inline]
    pub fn is_large_size(&self) -> bool {
        (self.flags & EntryFlags::LARGE_SIZE) != 0
    }

    #[inline]
    pub fn volume_idx(&self) -> u8 {
        ((self.flags >> 8) & 0x1F) as u8
    }

    #[inline]
    pub fn category(&self) -> FileCategory {
        FileCategory::from_u8(((self.flags >> 13) & 0x07) as u8)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortMode {
    Smart,
    ModifiedDesc,
    SizeDesc,
    NameAsc,
}

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub idx: u32,
    pub name: String,
    pub full_path: String,
    pub parent_dir: String,
    pub is_dir: bool,
    pub is_app_item: bool,
    pub category: FileCategory,
    pub modified_secs: u32,
    pub size: u64,
    pub score: i32,
    pub match_indices: Vec<u16>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct IndexStats {
    pub total_entries: usize,
    pub active_entries: usize,
    pub arena_bytes: usize,
    pub estimated_ram_bytes: usize,
    pub volumes: usize,
}

pub struct CompactIndex {
    pub volumes: Vec<String>,
    pub entries: Vec<FileEntry>,
    pub names: Vec<u8>,
    pub large_sizes: HashMap<u32, u64>,
    /// Cached top recent non-noise files sorted by modified_secs desc.
    recent_cache: Vec<u32>,
    recent_dirty: bool,
    active_count: usize,
}

impl Default for CompactIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl CompactIndex {
    pub fn new() -> Self {
        Self {
            volumes: Vec::new(),
            entries: Vec::new(),
            names: Vec::new(),
            large_sizes: HashMap::new(),
            recent_cache: Vec::new(),
            recent_dirty: true,
            active_count: 0,
        }
    }

    pub fn with_capacity(expected_entries: usize) -> Self {
        Self {
            volumes: Vec::with_capacity(8),
            entries: Vec::with_capacity(expected_entries),
            names: Vec::with_capacity(expected_entries * 22),
            large_sizes: HashMap::new(),
            recent_cache: Vec::with_capacity(256),
            recent_dirty: true,
            active_count: 0,
        }
    }

    pub fn from_parts(
        volumes: Vec<String>,
        entries: Vec<FileEntry>,
        names: Vec<u8>,
        large_sizes: HashMap<u32, u64>,
    ) -> Self {
        let active_count = entries.iter().filter(|e| !e.is_deleted()).count();
        let mut idx = Self {
            volumes,
            entries,
            names,
            large_sizes,
            recent_cache: Vec::with_capacity(256),
            recent_dirty: true,
            active_count,
        };
        idx.rebuild_recent_cache();
        idx
    }

    pub fn clear(&mut self) {
        self.volumes.clear();
        self.entries.clear();
        self.names.clear();
        self.large_sizes.clear();
        self.recent_cache.clear();
        self.recent_dirty = true;
        self.active_count = 0;
    }

    pub fn ensure_volume(&mut self, root_prefix: &str) -> u8 {
        let normalized = root_prefix.trim_end_matches('\\').to_string();
        if let Some(pos) = self
            .volumes
            .iter()
            .position(|v| v.eq_ignore_ascii_case(&normalized))
        {
            return pos as u8;
        }
        let idx = self.volumes.len().min(31) as u8;
        if self.volumes.len() < 32 {
            self.volumes.push(normalized);
        }
        idx
    }

    /// Ensures a directory path like `C:\Users\Foo\Desktop` exists as a proper parent chain
    /// anchored at its drive letter volume (`C:`), preventing volume table overflow.
    pub fn ensure_dir_chain(&mut self, full_dir_path: &str) -> (u8, u32) {
        let trimmed = full_dir_path.trim().trim_end_matches('\\');
        let bytes = trimmed.as_bytes();
        let (vol_str, rest) = if bytes.len() >= 2 && bytes[1] == b':' {
            (&trimmed[..2], trimmed[2..].trim_start_matches('\\'))
        } else {
            return (self.ensure_volume(trimmed), NO_PARENT);
        };
        let vol = self.ensure_volume(vol_str);
        if rest.is_empty() {
            return (vol, NO_PARENT);
        }

        let mut parent = NO_PARENT;
        for seg in rest.split('\\').filter(|s| !s.is_empty()) {
            // Check if child already exists under (vol, parent)
            let mut found = None;
            for (i, e) in self.entries.iter().enumerate() {
                if !e.is_deleted()
                    && e.is_dir()
                    && e.volume_idx() == vol
                    && e.parent_idx == parent
                    && self.entry_name_unchecked(e).eq_ignore_ascii_case(seg)
                {
                    found = Some(i as u32);
                    break;
                }
            }
            parent = match found {
                Some(existing) => existing,
                None => self.add_entry(vol, parent, seg, true, false, false, false, false, 0, 0),
            };
        }
        (vol, parent)
    }

    pub fn add_entry(
        &mut self,
        volume_idx: u8,
        parent_idx: u32,
        name: &str,
        is_dir: bool,
        hidden: bool,
        system: bool,
        is_noise: bool,
        is_app_item: bool,
        modified_secs: u32,
        size: u64,
    ) -> u32 {
        let idx = self.entries.len() as u32;
        let name_offset = self.names.len() as u32;
        let name_bytes = name.as_bytes();
        let clamped_len = name_bytes.len().min(u16::MAX as usize);
        self.names.extend_from_slice(&name_bytes[..clamped_len]);

        let mut base = 0u16;
        if is_dir {
            base |= EntryFlags::IS_DIR;
        }
        if hidden {
            base |= EntryFlags::HIDDEN;
        }
        if system {
            base |= EntryFlags::SYSTEM;
        }
        if contains_cjk(name) {
            base |= EntryFlags::HAS_CJK;
        }
        if is_noise || is_noise_name(name) {
            base |= EntryFlags::IS_NOISE;
        }
        if is_app_item {
            base |= EntryFlags::IS_APP_ITEM;
        }

        let size_lo = if size > u32::MAX as u64 {
            base |= EntryFlags::LARGE_SIZE;
            self.large_sizes.insert(idx, size);
            u32::MAX
        } else {
            size as u32
        };

        let cat = if is_app_item {
            FileCategory::App
        } else if is_dir {
            FileCategory::Other
        } else {
            let ext = name
                .rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .unwrap_or_default();
            FileCategory::from_extension(&ext)
        };

        let flags = EntryFlags::pack(base, volume_idx, cat);
        self.entries.push(FileEntry {
            parent_idx,
            name_offset,
            modified_secs,
            size_lo,
            name_len: clamped_len as u16,
            flags,
        });
        self.active_count += 1;
        self.recent_dirty = true;
        idx
    }

    /// Marks an entry deleted in O(1) without shifting existing parent indices.
    pub fn mark_deleted(&mut self, idx: u32) {
        if let Some(e) = self.entries.get_mut(idx as usize) {
            if !e.is_deleted() {
                e.flags |= EntryFlags::DELETED;
                self.active_count = self.active_count.saturating_sub(1);
                self.recent_dirty = true;
            }
        }
    }

    /// Updates metadata (modified time / size) of an existing entry (e.g. USN live update).
    pub fn update_metadata(&mut self, idx: u32, modified_secs: u32, size: u64) {
        if let Some(e) = self.entries.get_mut(idx as usize) {
            e.modified_secs = modified_secs;
            if size > u32::MAX as u64 {
                e.flags |= EntryFlags::LARGE_SIZE;
                e.size_lo = u32::MAX;
                self.large_sizes.insert(idx, size);
            } else {
                e.flags &= !EntryFlags::LARGE_SIZE;
                e.size_lo = size as u32;
                self.large_sizes.remove(&idx);
            }
            self.recent_dirty = true;
        }
    }

    /// Renames or moves an entry in-place (appends new name to arena).
    pub fn rename_entry(&mut self, idx: u32, new_parent_idx: u32, new_name: &str, modified_secs: u32) {
        if let Some(e) = self.entries.get_mut(idx as usize) {
            let name_offset = self.names.len() as u32;
            let bytes = new_name.as_bytes();
            let len = bytes.len().min(u16::MAX as usize);
            self.names.extend_from_slice(&bytes[..len]);
            e.parent_idx = new_parent_idx;
            e.name_offset = name_offset;
            e.name_len = len as u16;
            e.modified_secs = modified_secs;
            if contains_cjk(new_name) {
                e.flags |= EntryFlags::HAS_CJK;
            } else {
                e.flags &= !EntryFlags::HAS_CJK;
            }
            self.recent_dirty = true;
        }
    }

    /// Propagates noise flag from parent directories down to children in a single fast pass.
    pub fn propagate_noise_flags(&mut self, extra_excluded: &[String]) {
        let excluded_lower: Vec<String> = extra_excluded
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();

        // First mark directories whose names or shallow paths match known noisy locations
        let n = self.entries.len();
        let mut dir_noise = vec![false; n];
        for i in 0..n {
            let e = self.entries[i];
            if e.is_deleted() {
                continue;
            }
            if e.is_noise() || e.is_hidden_or_system() {
                dir_noise[i] = true;
                continue;
            }
            let name = self.entry_name_unchecked(&e);
            if e.is_dir() && is_noise_dir_name(name) {
                dir_noise[i] = true;
                self.entries[i].flags |= EntryFlags::IS_NOISE;
            }
        }

        // Propagate up/down via parent chain (fast memoized recursion without stack overflow)
        let mut state = vec![0u8; n]; // 0=unvisited, 1=clean, 2=noise
        for i in 0..n {
            if dir_noise[i] {
                state[i] = 2;
            }
        }

        let mut chain = Vec::with_capacity(32);
        for i in 0..n {
            if state[i] != 0 || self.entries[i].is_deleted() {
                continue;
            }
            chain.clear();
            let mut cur = i as u32;
            let mut resolved = 1u8;
            while cur != NO_PARENT && (cur as usize) < n {
                let s = state[cur as usize];
                if s != 0 {
                    resolved = s;
                    break;
                }
                if chain.len() > 64 {
                    break;
                }
                chain.push(cur as usize);
                cur = self.entries[cur as usize].parent_idx;
            }
            for &node in &chain {
                state[node] = resolved;
                if resolved == 2 {
                    self.entries[node].flags |= EntryFlags::IS_NOISE;
                }
            }
        }

        // Also check user-configured multi-segment exclusions (e.g. "windows\\winsxs")
        if !excluded_lower.is_empty() {
            for i in 0..n {
                let e = self.entries[i];
                if e.is_deleted() || e.is_noise() || !e.is_dir() {
                    continue;
                }
                let path = self.resolve_path(i as u32).to_ascii_lowercase();
                if excluded_lower.iter().any(|ex| path.contains(ex.as_str())) {
                    self.entries[i].flags |= EntryFlags::IS_NOISE;
                }
            }
        }
        self.recent_dirty = true;
    }

    /// Rebuilds the cached Top 250 most recently modified user files so blank search opens in <0.1ms.
    pub fn rebuild_recent_cache(&mut self) {
        if !self.recent_dirty {
            return;
        }
        let mut heap: Vec<(u32, u32)> = Vec::with_capacity(512);
        let max_keep = 250usize;
        let mut min_ts = 0u32;

        for (i, e) in self.entries.iter().enumerate() {
            if e.is_deleted()
                || e.is_dir()
                || e.is_noise()
                || e.is_hidden_or_system()
                || e.is_app_item()
                || e.modified_secs == 0
            {
                continue;
            }
            if heap.len() >= max_keep && e.modified_secs <= min_ts {
                continue;
            }
            heap.push((e.modified_secs, i as u32));
            if heap.len() >= max_keep * 2 {
                heap.sort_unstable_by(|a, b| b.0.cmp(&a.0));
                heap.truncate(max_keep);
                min_ts = heap.last().map(|x| x.0).unwrap_or(0);
            }
        }

        heap.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        heap.truncate(max_keep);
        self.recent_cache = heap.into_iter().map(|(_, idx)| idx).collect();
        self.recent_dirty = false;
    }

    #[inline]
    pub fn entry_name_unchecked(&self, e: &FileEntry) -> &str {
        let start = e.name_offset as usize;
        let end = start + e.name_len as usize;
        std::str::from_utf8(&self.names[start..end]).unwrap_or("")
    }

    #[inline]
    pub fn entry_name(&self, idx: u32) -> &str {
        self.entries
            .get(idx as usize)
            .map(|e| self.entry_name_unchecked(e))
            .unwrap_or("")
    }

    #[inline]
    pub fn entry_size(&self, idx: u32) -> u64 {
        let Some(e) = self.entries.get(idx as usize) else {
            return 0;
        };
        if e.is_large_size() {
            self.large_sizes.get(&idx).copied().unwrap_or(e.size_lo as u64)
        } else {
            e.size_lo as u64
        }
    }

    /// Reconstructs full Windows path on demand by walking `parent_idx`.
    pub fn resolve_path(&self, idx: u32) -> String {
        let Some(entry) = self.entries.get(idx as usize) else {
            return String::new();
        };
        let mut parts: Vec<&str> = Vec::with_capacity(10);
        let mut cur = idx;
        let mut guard = 0;
        while cur != NO_PARENT && guard < 64 {
            let Some(e) = self.entries.get(cur as usize) else {
                break;
            };
            let name = self.entry_name_unchecked(e);
            if !name.is_empty() {
                parts.push(name);
            }
            cur = e.parent_idx;
            guard += 1;
        }
        let vol = self
            .volumes
            .get(entry.volume_idx() as usize)
            .map(|s| s.as_str())
            .unwrap_or("");
        let total_len: usize = vol.len() + parts.iter().map(|p| p.len() + 1).sum::<usize>();
        let mut path = String::with_capacity(total_len + 2);
        if !vol.is_empty() {
            path.push_str(vol);
        }
        for part in parts.into_iter().rev() {
            if !path.is_empty() && !path.ends_with('\\') {
                path.push('\\');
            }
            path.push_str(part);
        }
        if path.len() == 2 && path.ends_with(':') {
            path.push('\\');
        }
        path
    }

    pub fn stats(&self) -> IndexStats {
        let entries_bytes = self.entries.capacity() * std::mem::size_of::<FileEntry>();
        let arena_bytes = self.names.capacity();
        let extra = self.large_sizes.capacity() * 16 + self.recent_cache.capacity() * 4;
        IndexStats {
            total_entries: self.entries.len(),
            active_entries: self.active_count,
            arena_bytes: self.names.len(),
            estimated_ram_bytes: entries_bytes + arena_bytes + extra,
            volumes: self.volumes.len(),
        }
    }

    pub fn shrink_to_fit(&mut self) {
        self.entries.shrink_to_fit();
        self.names.shrink_to_fit();
        self.large_sizes.shrink_to_fit();
    }

    /// Executes a read-only (`&self`) search query with advanced syntax enabled by default.
    pub fn search(
        &self,
        raw_query: &str,
        sort_mode: SortMode,
        category_override: Option<FileCategory>,
        only_dirs_override: bool,
        only_apps_override: bool,
        hide_noise_when_empty: bool,
        limit: usize,
        frecency: Option<&FrecencyStore>,
    ) -> Vec<SearchResult> {
        self.search_with_syntax(
            raw_query,
            sort_mode,
            category_override,
            only_dirs_override,
            only_apps_override,
            hide_noise_when_empty,
            true,
            limit,
            frecency,
        )
    }

    /// Executes a read-only (`&self`) search query with explicit advanced syntax toggle.
    pub fn search_with_syntax(
        &self,
        raw_query: &str,
        sort_mode: SortMode,
        category_override: Option<FileCategory>,
        only_dirs_override: bool,
        only_apps_override: bool,
        hide_noise_when_empty: bool,
        advanced_syntax: bool,
        limit: usize,
        frecency: Option<&FrecencyStore>,
    ) -> Vec<SearchResult> {
        let mut parsed = parse_query_with_mode(raw_query, advanced_syntax);
        if parsed.branches.is_empty()
            && (category_override.is_some() || only_dirs_override || only_apps_override)
        {
            parsed.branches.push(QueryBranch::default());
        }
        for b in &mut parsed.branches {
            if let Some(cat) = category_override {
                b.category = Some(cat);
                if cat != FileCategory::App {
                    b.only_files = true;
                }
            }
            if only_dirs_override {
                b.only_dirs = true;
            }
            if only_apps_override {
                b.only_apps = true;
            }
        }

        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs().min(u32::MAX as u64) as u32)
            .unwrap_or(0);

        // Fast path: blank query + default recent files view
        if parsed.is_empty() && hide_noise_when_empty && !self.recent_cache.is_empty() {
            return self
                .recent_cache
                .iter()
                .filter(|&&idx| {
                    self.entries
                        .get(idx as usize)
                        .map(|e| !e.is_deleted() && !e.is_noise())
                        .unwrap_or(false)
                })
                .take(limit)
                .map(|&idx| self.materialize_result(idx, 0, Vec::new()))
                .collect();
        }

        let branch_cutoffs: Vec<Option<(u32, u32)>> = parsed
            .branches
            .iter()
            .map(|b| compute_time_cutoff(b.time_filter, now_secs))
            .collect();
        let has_any_text = parsed.has_any_text_terms();
        let entries_len = self.entries.len();
        let keep_k = (limit * 4).clamp(160, 400);

        let mut candidates: Vec<(u32, i32, u32, u64)> = (0..entries_len)
            .into_par_iter()
            .fold(
                || Vec::<(u32, i32, u32, u64)>::with_capacity(keep_k + 32),
                |mut local, i| {
                    let e = &self.entries[i];
                    if e.is_deleted() {
                        return local;
                    }
                    let name = self.entry_name_unchecked(e);
                    if name.is_empty() {
                        return local;
                    }
                    let size = if e.is_large_size() {
                        self.large_sizes
                            .get(&(i as u32))
                            .copied()
                            .unwrap_or(e.size_lo as u64)
                    } else {
                        e.size_lo as u64
                    };

                    // Evaluate OR branches — keep highest scoring matching branch
                    let mut best_branch_score: Option<i32> = None;
                    for (bi, branch) in parsed.branches.iter().enumerate() {
                        if let Some(sc) = self.eval_branch(
                            i as u32,
                            e,
                            name,
                            size,
                            branch,
                            branch_cutoffs[bi],
                            hide_noise_when_empty,
                        ) {
                            best_branch_score = Some(match best_branch_score {
                                Some(prev) => prev.max(sc),
                                None => sc,
                            });
                        }
                    }
                    let Some(mut total_score) = best_branch_score else {
                        return local;
                    };

                    // Ranking boosts & penalties
                    if e.is_app_item() {
                        total_score += 180;
                    } else if e.is_dir() {
                        total_score += 35;
                    }
                    if e.is_noise() {
                        total_score -= 260;
                    } else if e.is_hidden_or_system() {
                        total_score -= 140;
                    }

                    // Recency boost
                    let age_secs = now_secs.saturating_sub(e.modified_secs);
                    if age_secs < 3600 {
                        total_score += 95;
                    } else if age_secs < 86400 {
                        total_score += 65;
                    } else if age_secs < 86400 * 7 {
                        total_score += 35;
                    } else if age_secs < 86400 * 30 {
                        total_score += 15;
                    }

                    local.push((i as u32, total_score, e.modified_secs, size));
                    if local.len() >= keep_k * 2 {
                        local.sort_unstable_by(|a, b| compare_cand(a, b, sort_mode, has_any_text));
                        local.truncate(keep_k);
                    }
                    local
                },
            )
            .reduce(Vec::new, |mut a, mut b| {
                a.append(&mut b);
                if a.len() > keep_k * 2 {
                    a.sort_unstable_by(|x, y| compare_cand(x, y, sort_mode, has_any_text));
                    a.truncate(keep_k);
                }
                a
            });

        // Apply frecency boost on top bounded candidates
        if let Some(frec) = frecency {
            if candidates.len() > keep_k {
                candidates.select_nth_unstable_by(keep_k, |a, b| {
                    compare_cand(a, b, sort_mode, has_any_text)
                });
                candidates.truncate(keep_k);
            }
            for item in &mut candidates {
                let path = self.resolve_path(item.0);
                item.1 += frec.score_boost(&path, now_secs);
            }
        }

        candidates.sort_unstable_by(|a, b| {
            if sort_mode == SortMode::NameAsc {
                let na = self.entry_name(a.0);
                let nb = self.entry_name(b.0);
                na.cmp(nb)
            } else {
                compare_cand(a, b, sort_mode, has_any_text)
            }
        });
        candidates.truncate(limit);

        // Compute highlight character indices ONLY for the final Top `limit` (<=80) results!
        candidates
            .into_iter()
            .map(|(idx, score, _, _)| {
                let mut indices: Vec<u16> = Vec::new();
                if has_any_text {
                    let e = self.entries[idx as usize];
                    let name = self.entry_name_unchecked(&e);
                    for branch in &parsed.branches {
                        for matcher in &branch.name_matchers {
                            collect_highlight_indices(name, matcher, e.has_cjk(), &mut indices);
                        }
                    }
                    indices.sort_unstable();
                    indices.dedup();
                }
                self.materialize_result(idx, score, indices)
            })
            .collect()
    }

    #[inline]
    fn eval_branch(
        &self,
        idx: u32,
        e: &FileEntry,
        name: &str,
        size: u64,
        branch: &QueryBranch,
        time_cutoff: Option<(u32, u32)>,
        hide_noise_when_empty: bool,
    ) -> Option<i32> {
        if branch.only_dirs && !e.is_dir() {
            return None;
        }
        if branch.only_files && e.is_dir() {
            return None;
        }
        if branch.only_apps && !e.is_app_item() && e.category() != FileCategory::App {
            return None;
        }
        if let Some(cat) = branch.category {
            if e.category() != cat {
                return None;
            }
        }
        if !branch.has_text_terms()
            && hide_noise_when_empty
            && (e.is_noise() || e.is_hidden_or_system())
        {
            return None;
        }
        if let Some((min_ts, max_ts)) = time_cutoff {
            if e.modified_secs < min_ts || e.modified_secs > max_ts {
                return None;
            }
        }
        if let Some(sf) = branch.size_filter {
            match sf {
                SizeFilter::GreaterThan(min_b) if size < min_b => return None,
                SizeFilter::LessThan(max_b) if size > max_b => return None,
                SizeFilter::Between(lo, hi) if size < lo || size > hi => return None,
                SizeFilter::Empty if size != 0 || e.is_dir() => return None,
                _ => {}
            }
        }
        if !branch.extensions.is_empty() {
            let ext = name
                .rsplit_once('.')
                .map(|(_, ext)| ext.to_ascii_lowercase())
                .unwrap_or_default();
            if !branch.extensions.iter().any(|allowed| allowed == &ext) {
                return None;
            }
        }

        let mut total_score = 0i32;
        for matcher in &branch.name_matchers {
            let sc = match matcher {
                NameMatcher::Normal(term) => match_score_only(name, term, e.has_cjk())?,
                NameMatcher::ExactPhrase(phrase) => {
                    if name.to_lowercase().contains(phrase.as_str()) {
                        620
                    } else {
                        return None;
                    }
                }
                NameMatcher::ExactFilename(target) => {
                    if name.eq_ignore_ascii_case(target) || name.to_lowercase() == *target {
                        900
                    } else {
                        return None;
                    }
                }
                NameMatcher::Wildcard { regex, .. } => {
                    if regex.is_match(name) {
                        580
                    } else {
                        return None;
                    }
                }
                NameMatcher::Regex { regex, .. } => {
                    if regex.is_match(name) {
                        600
                    } else {
                        return None;
                    }
                }
            };
            total_score += sc;
        }

        if !branch.path_terms.is_empty() || !branch.exclude_terms.is_empty() {
            let path_lower = self.resolve_path(idx).to_ascii_lowercase();
            if branch
                .exclude_terms
                .iter()
                .any(|ex| path_lower.contains(ex.as_str()))
            {
                return None;
            }
            for pt in &branch.path_terms {
                if !path_lower.contains(pt.as_str()) {
                    let matched_seg = path_lower
                        .split('\\')
                        .any(|seg| match_score_only(seg, pt, contains_cjk(seg)).is_some());
                    if !matched_seg {
                        return None;
                    }
                }
                total_score += 80;
            }
        }

        Some(total_score)
    }

    fn materialize_result(&self, idx: u32, score: i32, match_indices: Vec<u16>) -> SearchResult {
        let e = self.entries[idx as usize];
        let name = self.entry_name_unchecked(&e).to_string();
        let full_path = self.resolve_path(idx);
        let parent_dir = match full_path.rfind('\\') {
            Some(pos) if pos > 2 => full_path[..pos].to_string(),
            Some(pos) => full_path[..=pos].to_string(),
            None => String::new(),
        };
        SearchResult {
            idx,
            name,
            full_path,
            parent_dir,
            is_dir: e.is_dir(),
            is_app_item: e.is_app_item(),
            category: e.category(),
            modified_secs: e.modified_secs,
            size: self.entry_size(idx),
            score,
            match_indices,
        }
    }
}

#[inline]
fn compare_cand(
    a: &(u32, i32, u32, u64),
    b: &(u32, i32, u32, u64),
    sort_mode: SortMode,
    has_name_terms: bool,
) -> std::cmp::Ordering {
    match sort_mode {
        SortMode::ModifiedDesc => b.2.cmp(&a.2).then_with(|| b.1.cmp(&a.1)),
        SortMode::SizeDesc => b.3.cmp(&a.3).then_with(|| b.2.cmp(&a.2)),
        SortMode::Smart | SortMode::NameAsc => {
            if !has_name_terms {
                // When filtering by category/folder with no search word, newest first!
                b.2.cmp(&a.2).then_with(|| b.1.cmp(&a.1))
            } else {
                b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2))
            }
        }
    }
}

fn compute_time_cutoff(tf: Option<TimeFilter>, now_secs: u32) -> Option<(u32, u32)> {
    match tf? {
        TimeFilter::Today => Some((now_secs.saturating_sub(86400), u32::MAX)),
        TimeFilter::Yesterday => Some((
            now_secs.saturating_sub(86400 * 2),
            now_secs.saturating_sub(86400),
        )),
        TimeFilter::WithinDays(d) => Some((
            now_secs.saturating_sub(86400u32.saturating_mul(d)),
            u32::MAX,
        )),
        TimeFilter::Range(s, e) => Some((s, e)),
    }
}

fn collect_highlight_indices(name: &str, matcher: &NameMatcher, has_cjk: bool, out: &mut Vec<u16>) {
    match matcher {
        NameMatcher::Normal(term) => {
            if let Some(m) = match_name_or_pinyin(name, term, has_cjk) {
                out.extend(m.match_indices);
            }
        }
        NameMatcher::ExactPhrase(phrase) => {
            let nl: Vec<char> = name
                .chars()
                .map(|c| c.to_lowercase().next().unwrap_or(c))
                .collect();
            let pl: Vec<char> = phrase.chars().collect();
            if pl.len() <= nl.len() {
                for start in 0..=nl.len() - pl.len() {
                    if nl[start..start + pl.len()] == pl[..] {
                        for k in start..start + pl.len() {
                            out.push(k as u16);
                        }
                        break;
                    }
                }
            }
        }
        NameMatcher::ExactFilename(_) => {
            for k in 0..name.chars().count() {
                out.push(k as u16);
            }
        }
        NameMatcher::Wildcard { regex, .. } | NameMatcher::Regex { regex, .. } => {
            if let Some(m) = regex.find(name) {
                let start_ci = name[..m.start()].chars().count();
                let len_ci = name[m.start()..m.end()].chars().count();
                for k in start_ci..start_ci + len_ci {
                    out.push(k as u16);
                }
            }
        }
    }
}

pub fn is_noise_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("~$")
        || lower.starts_with("._")
        || lower.ends_with(".tmp")
        || lower.ends_with(".temp")
        || lower.ends_with(".bak")
        || lower.ends_with(".etl")
        || lower.ends_with(".pf")
        || lower.ends_with(".log")
        || lower.ends_with(".log1")
        || lower.ends_with(".log2")
        || lower.ends_with(".blf")
        || lower.ends_with(".regtrans-ms")
        || lower.ends_with(".db")
        || lower.ends_with(".db-wal")
        || lower.ends_with(".db-shm")
        || lower.ends_with(".db-journal")
        || lower.ends_with(".db-incremental")
        || lower.ends_with(".material")
        || lower.ends_with(".ldb")
        || lower.ends_with(".lock")
        || lower.ends_with(".dat")
        || lower.ends_with(".sqlite")
        || lower.ends_with(".sqlite-wal")
        || lower == "desktop.ini"
        || lower == "thumbs.db"
        || lower == "ntuser.dat"
}

pub fn is_noise_dir_name(name: &str) -> bool {
    if name.starts_with('.') {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "$recycle.bin"
            | "system volume information"
            | "winsxs"
            | "servicing"
            | "softwaredistribution"
            | "prefetch"
            | "temp"
            | "tmp"
            | "cache"
            | "cache2"
            | "code cache"
            | "gpucache"
            | "shadercache"
            | "crashpad"
            | "node_modules"
            | "__pycache__"
            | ".git"
            | ".cache"
            | ".venv"
            | "target"
            | "obj"
            | "windows"
            | "programdata"
            | "appdata"
            | "db_storage"
            | "xwechat_files"
            | "nt_qq"
            | "nt_data"
            | "all users"
            | "msg"
            | "indexeddb"
            | "local storage"
            | "service worker"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_is_strictly_20_bytes() {
        assert_eq!(std::mem::size_of::<FileEntry>(), 20);
    }

    #[test]
    fn index_recency_and_pinyin_search() {
        let mut idx = CompactIndex::new();
        let vol = idx.ensure_volume("D:");
        let docs = idx.add_entry(vol, NO_PARENT, "文档", true, false, false, false, false, 1000, 0);
        idx.add_entry(vol, docs, "旧报告.docx", false, false, false, false, false, 1700000000, 12000);
        idx.add_entry(vol, docs, "2026电子发票.pdf", false, false, false, false, false, 1767100000, 88000);
        idx.add_entry(vol, docs, "刚保存的截图.png", false, false, false, false, false, 1767150000, 540000);
        idx.rebuild_recent_cache();

        // Blank search returns newest modified file FIRST
        let recent = idx.search("", SortMode::Smart, None, false, false, true, 10, None);
        assert_eq!(recent.len(), 3);
        assert_eq!(recent[0].name, "刚保存的截图.png");
        assert_eq!(recent[1].name, "2026电子发票.pdf");
        assert_eq!(recent[0].full_path, r"D:\文档\刚保存的截图.png");

        // Pinyin initials search
        let res = idx.search("dzfp", SortMode::Smart, None, false, false, true, 10, None);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].name, "2026电子发票.pdf");
        assert_eq!(res[0].match_indices, vec![4, 5, 6, 7]);
    }
}
