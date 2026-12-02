use std::borrow::Cow;
use std::cell::RefCell;
use std::env;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use rustc_hash::FxHashMap;
use skrifa::instance::{LocationRef, Size};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use vello::peniko::{Blob, Font as VelloFont};

use crate::canvas::draw::{TextStyle, is_monospace_family};

pub(crate) const FONT_TTF: &[u8] = include_bytes!("../../../../../resources/fonts/Ubuntu-R.ttf");
pub(crate) const FONT_BOLD_TTF: &[u8] =
    include_bytes!("../../../../../resources/fonts/Ubuntu-B.ttf");
pub(crate) const FONT_MONO_TTF: &[u8] =
    include_bytes!("../../../../../resources/fonts/UbuntuMono-R.ttf");
pub(crate) const FONT_MONO_BOLD_TTF: &[u8] =
    include_bytes!("../../../../../resources/fonts/UbuntuMono-B.ttf");

pub fn font() -> &'static fontdue::Font {
    static FONT: OnceLock<fontdue::Font> = OnceLock::new();
    FONT.get_or_init(|| {
        fontdue::Font::from_bytes(FONT_TTF, fontdue::FontSettings::default()).expect("Ubuntu-R.ttf")
    })
}

pub fn font_bold() -> &'static fontdue::Font {
    static FONT_BOLD: OnceLock<fontdue::Font> = OnceLock::new();
    FONT_BOLD.get_or_init(|| {
        fontdue::Font::from_bytes(FONT_BOLD_TTF, fontdue::FontSettings::default())
            .expect("Ubuntu-B.ttf")
    })
}

pub fn font_mono() -> &'static fontdue::Font {
    static FONT_MONO: OnceLock<fontdue::Font> = OnceLock::new();
    FONT_MONO.get_or_init(|| {
        fontdue::Font::from_bytes(FONT_MONO_TTF, fontdue::FontSettings::default())
            .expect("UbuntuMono-R.ttf")
    })
}

pub fn font_mono_bold() -> &'static fontdue::Font {
    static FONT_MONO_BOLD: OnceLock<fontdue::Font> = OnceLock::new();
    FONT_MONO_BOLD.get_or_init(|| {
        fontdue::Font::from_bytes(FONT_MONO_BOLD_TTF, fontdue::FontSettings::default())
            .expect("UbuntuMono-B.ttf")
    })
}

/// A resolved font face ready for both `skrifa` measurement and Vello rendering.
#[derive(Clone)]
pub struct ResolvedFont {
    font: VelloFont,
    is_fixed_pitch: bool,
}

impl ResolvedFont {
    pub fn vello_font(&self) -> &VelloFont {
        &self.font
    }

    pub fn font_ref(&self) -> Option<FontRef<'_>> {
        FontRef::from_index(self.font.data.data(), self.font.index).ok()
    }

    pub fn is_fixed_pitch(&self) -> bool {
        self.is_fixed_pitch
    }
}

pub fn bundled_font(bold: bool, mono: bool) -> &'static ResolvedFont {
    static REGULAR: OnceLock<ResolvedFont> = OnceLock::new();
    static BOLD: OnceLock<ResolvedFont> = OnceLock::new();
    static MONO_REGULAR: OnceLock<ResolvedFont> = OnceLock::new();
    static MONO_BOLD: OnceLock<ResolvedFont> = OnceLock::new();
    let (slot, bytes) = match (bold, mono) {
        (false, false) => (&REGULAR, FONT_TTF),
        (true, false) => (&BOLD, FONT_BOLD_TTF),
        (false, true) => (&MONO_REGULAR, FONT_MONO_TTF),
        (true, true) => (&MONO_BOLD, FONT_MONO_BOLD_TTF),
    };
    slot.get_or_init(|| ResolvedFont {
        font: VelloFont::new(Blob::new(Arc::new(bytes)), 0),
        is_fixed_pitch: mono,
    })
}

/// Resolve a font family (bundled or installed system font) for measurement and rendering.
///
/// Generic aliases (`""`, `"SansSerif"`, `"Sans-Serif"`, `"Monospace"`) and bundled
/// `"Ubuntu"` / `"Ubuntu Mono"` resolve immediately without touching disk. Any other
/// family name is looked up against installed system fonts (lazily indexed once),
/// falling back to bundled Ubuntu / Ubuntu Mono if not installed.
pub fn resolve_font(family: &str, bold: bool, fixed_width: bool) -> ResolvedFont {
    let trimmed = family.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("sansserif")
        || trimmed.eq_ignore_ascii_case("sans-serif")
    {
        return bundled_font(bold, fixed_width).clone();
    }
    if trimmed.eq_ignore_ascii_case("monospace") || trimmed.eq_ignore_ascii_case("ubuntu mono") {
        return bundled_font(bold, true).clone();
    }
    if trimmed.eq_ignore_ascii_case("ubuntu") {
        return bundled_font(bold, false).clone();
    }

    let key = (trimmed.to_ascii_lowercase(), bold);
    let cache = resolved_font_cache();
    if let Ok(guard) = cache.read()
        && let Some(cached) = guard.get(&key)
    {
        return match cached {
            Some(found) => found.clone(),
            None => bundled_font(bold, fixed_width || is_monospace_family(trimmed)).clone(),
        };
    }

    let loaded = load_system_font(&key.0, bold);
    if let Ok(mut guard) = cache.write() {
        guard.insert(key, loaded.clone());
    }
    match loaded {
        Some(found) => found,
        None => bundled_font(bold, fixed_width || is_monospace_family(trimmed)).clone(),
    }
}

/// Returns `true` if the requested font family resolves to a real installed system font
/// (or a bundled font when requesting Ubuntu / Ubuntu Mono).
pub fn has_system_font(family: &str) -> bool {
    let trimmed = family.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.eq_ignore_ascii_case("ubuntu") || trimmed.eq_ignore_ascii_case("ubuntu mono") {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    system_font_index().faces_by_family.contains_key(&lower)
}

/// Fixed-width cell advance for forcing uniform character width on a proportional font.
pub fn fixed_cell_advance(font_ref: &FontRef<'_>, px: f32) -> f32 {
    let glyph_metrics = font_ref.glyph_metrics(Size::new(px), LocationRef::default());
    let charmap = font_ref.charmap();
    let adv = |ch: char| -> f32 {
        charmap
            .map(u32::from(ch))
            .and_then(|gid| glyph_metrics.advance_width(gid))
            .unwrap_or(0.0)
    };
    let w0 = adv('0');
    let wm = adv('M');
    let ww = adv('W');
    w0.max(wm).max(ww * 0.85).max(px * 0.6)
}

/// Line metrics for a resolved font at pixel size `px`, matching `vello_draw::draw_text`.
pub fn font_line_metrics(font_ref: &FontRef<'_>, px: f32) -> (f32, f32) {
    let metrics = font_ref.metrics(Size::new(px), LocationRef::default());
    let ascent = if metrics.ascent.abs() > 0.01 {
        metrics.ascent
    } else {
        px
    };
    let line_height = (ascent - metrics.descent + metrics.leading).max(px);
    (ascent, line_height)
}

fn resolved_font_cache() -> &'static RwLock<FxHashMap<(String, bool), Option<ResolvedFont>>> {
    static CACHE: OnceLock<RwLock<FxHashMap<(String, bool), Option<ResolvedFont>>>> =
        OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(FxHashMap::default()))
}

struct IndexedFace {
    path: PathBuf,
    face_index: u32,
    weight_class: u16,
    width_class: u16,
    is_italic: bool,
    is_typographic_match: bool,
}

struct SystemFontIndex {
    faces_by_family: FxHashMap<String, Vec<IndexedFace>>,
}

fn system_font_index() -> &'static SystemFontIndex {
    static INDEX: OnceLock<SystemFontIndex> = OnceLock::new();
    INDEX.get_or_init(build_system_font_index)
}

fn load_system_font(lower_family: &str, bold: bool) -> Option<ResolvedFont> {
    let index = system_font_index();
    if let Some(found) = load_best_face(index, lower_family, bold) {
        return Some(found);
    }
    if lower_family == "serif" {
        for candidate in [
            "times new roman",
            "georgia",
            "liberation serif",
            "dejavu serif",
            "noto serif",
            "times",
        ] {
            if let Some(found) = load_best_face(index, candidate, bold) {
                return Some(found);
            }
        }
    }
    None
}

fn load_best_face(index: &SystemFontIndex, lower_family: &str, bold: bool) -> Option<ResolvedFont> {
    let faces = index.faces_by_family.get(lower_family)?;
    let target_weight: u16 = if bold { 700 } else { 400 };
    let mut ranked: Vec<&IndexedFace> = faces.iter().collect();
    ranked.sort_by_key(|f| {
        (
            u8::from(f.is_italic),
            f.width_class.abs_diff(5),
            f.weight_class.abs_diff(target_weight),
            u8::from(!f.is_typographic_match),
        )
    });

    for face in ranked {
        let Ok(bytes) = fs::read(&face.path) else {
            continue;
        };
        let blob = Blob::new(Arc::new(bytes));
        let Ok(font_ref) = FontRef::from_index(blob.data(), face.face_index) else {
            continue;
        };
        let is_fixed_pitch = detect_fixed_pitch(&font_ref);
        return Some(ResolvedFont {
            font: VelloFont::new(blob, face.face_index),
            is_fixed_pitch,
        });
    }
    None
}

fn detect_fixed_pitch(font_ref: &FontRef<'_>) -> bool {
    let gm = font_ref.glyph_metrics(Size::new(16.0), LocationRef::default());
    let cmap = font_ref.charmap();
    let wi = cmap
        .map(u32::from('i'))
        .and_then(|gid| gm.advance_width(gid));
    let ww = cmap
        .map(u32::from('W'))
        .and_then(|gid| gm.advance_width(gid));
    match (wi, ww) {
        (Some(a), Some(b)) if a > 0.0 && b > 0.0 => (a - b).abs() < 1e-2,
        _ => false,
    }
}

fn build_system_font_index() -> SystemFontIndex {
    let mut faces_by_family: FxHashMap<String, Vec<IndexedFace>> = FxHashMap::default();
    for dir in system_font_dirs() {
        scan_font_dir(&dir, &mut faces_by_family, 0);
    }
    SystemFontIndex { faces_by_family }
}

fn system_font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Some(windir) = env::var_os("WINDIR").or_else(|| env::var_os("SystemRoot")) {
            dirs.push(PathBuf::from(windir).join("Fonts"));
        } else {
            dirs.push(PathBuf::from(r"C:\Windows\Fonts"));
        }
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            dirs.push(
                PathBuf::from(local)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Fonts"),
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/System/Library/Fonts"));
        dirs.push(PathBuf::from("/Library/Fonts"));
        if let Some(home) = dirs::home_dir() {
            dirs.push(home.join("Library").join("Fonts"));
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        dirs.push(PathBuf::from("/usr/share/fonts"));
        dirs.push(PathBuf::from("/usr/local/share/fonts"));
        if let Some(xdg) = env::var_os("XDG_DATA_HOME") {
            dirs.push(PathBuf::from(xdg).join("fonts"));
        }
        if let Some(home) = dirs::home_dir() {
            dirs.push(home.join(".local").join("share").join("fonts"));
            dirs.push(home.join(".fonts"));
        }
    }
    dirs
}

fn scan_font_dir(dir: &Path, out: &mut FxHashMap<String, Vec<IndexedFace>>, depth: u8) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            scan_font_dir(&path, out, depth + 1);
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !matches!(
            ext.to_ascii_lowercase().as_str(),
            "ttf" | "otf" | "ttc" | "otc"
        ) {
            continue;
        }
        index_font_file(&path, out);
    }
}

fn index_font_file(path: &Path, out: &mut FxHashMap<String, Vec<IndexedFace>>) {
    let Ok(mut file) = File::open(path) else {
        return;
    };
    let mut magic = [0u8; 12];
    if file.read_exact(&mut magic).is_err() {
        return;
    }
    let face_offsets: Vec<u32> = if &magic[0..4] == b"ttcf" {
        let count = u32::from_be_bytes([magic[8], magic[9], magic[10], magic[11]]).min(64);
        let mut buf = vec![0u8; (count as usize) * 4];
        if file.read_exact(&mut buf).is_err() {
            return;
        }
        buf.chunks_exact(4)
            .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    } else if matches!(&magic[0..4], [0, 1, 0, 0] | b"OTTO" | b"true") {
        vec![0]
    } else {
        return;
    };

    for (face_idx, offset) in face_offsets.into_iter().enumerate() {
        let Some(meta) = parse_sfnt_face_meta(&mut file, u64::from(offset)) else {
            continue;
        };
        for (family_lower, is_typo) in meta.families {
            out.entry(family_lower).or_default().push(IndexedFace {
                path: path.to_path_buf(),
                face_index: face_idx as u32,
                weight_class: meta.weight_class,
                width_class: meta.width_class,
                is_italic: meta.is_italic,
                is_typographic_match: is_typo,
            });
        }
    }
}

struct ParsedFaceMeta {
    families: Vec<(String, bool)>,
    weight_class: u16,
    width_class: u16,
    is_italic: bool,
}

fn parse_sfnt_face_meta(file: &mut File, face_offset: u64) -> Option<ParsedFaceMeta> {
    file.seek(SeekFrom::Start(face_offset)).ok()?;
    let mut header = [0u8; 12];
    file.read_exact(&mut header).ok()?;
    if !matches!(&header[0..4], [0, 1, 0, 0] | b"OTTO" | b"true") {
        return None;
    }
    let num_tables = u16::from_be_bytes([header[4], header[5]]).min(128) as usize;
    let mut records = vec![0u8; num_tables * 16];
    file.read_exact(&mut records).ok()?;

    let mut name_loc: Option<(u32, u32)> = None;
    let mut os2_loc: Option<(u32, u32)> = None;
    let mut head_loc: Option<(u32, u32)> = None;

    for rec in records.chunks_exact(16) {
        let tag = &rec[0..4];
        let off = u32::from_be_bytes([rec[8], rec[9], rec[10], rec[11]]);
        let len = u32::from_be_bytes([rec[12], rec[13], rec[14], rec[15]]);
        match tag {
            b"name" => name_loc = Some((off, len)),
            b"OS/2" => os2_loc = Some((off, len)),
            b"head" => head_loc = Some((off, len)),
            _ => {}
        }
    }

    let (name_off, name_len) = name_loc?;
    if name_len < 6 || name_len > 256 * 1024 {
        return None;
    }
    let mut name_buf = vec![0u8; name_len as usize];
    file.seek(SeekFrom::Start(u64::from(name_off))).ok()?;
    file.read_exact(&mut name_buf).ok()?;
    let families = parse_name_families(&name_buf);
    if families.is_empty() {
        return None;
    }

    let mut weight_class = 400u16;
    let mut width_class = 5u16;
    let mut is_italic = false;

    if let Some((off, len)) = os2_loc
        && len >= 8
    {
        let read_len = (len as usize).min(64);
        let mut buf = vec![0u8; read_len];
        if file.seek(SeekFrom::Start(u64::from(off))).is_ok() && file.read_exact(&mut buf).is_ok() {
            let w = u16::from_be_bytes([buf[4], buf[5]]);
            if (100..=1000).contains(&w) {
                weight_class = w;
            }
            let wd = u16::from_be_bytes([buf[6], buf[7]]);
            if (1..=9).contains(&wd) {
                width_class = wd;
            }
            if buf.len() >= 64 {
                let fs_sel = u16::from_be_bytes([buf[62], buf[63]]);
                if (fs_sel & 0x0001) != 0 || (fs_sel & 0x0200) != 0 {
                    is_italic = true;
                }
            }
        }
    }

    if let Some((off, len)) = head_loc
        && len >= 46
    {
        let mut buf = [0u8; 46];
        if file.seek(SeekFrom::Start(u64::from(off))).is_ok() && file.read_exact(&mut buf).is_ok() {
            let mac_style = u16::from_be_bytes([buf[44], buf[45]]);
            if (mac_style & 0x0002) != 0 {
                is_italic = true;
            }
        }
    }

    Some(ParsedFaceMeta {
        families,
        weight_class,
        width_class,
        is_italic,
    })
}

fn parse_name_families(buf: &[u8]) -> Vec<(String, bool)> {
    if buf.len() < 6 {
        return Vec::new();
    }
    let count = u16::from_be_bytes([buf[2], buf[3]]) as usize;
    let string_offset = u16::from_be_bytes([buf[4], buf[5]]) as usize;
    let mut families: Vec<(String, bool)> = Vec::new();

    for i in 0..count {
        let rec_off = 6 + i * 12;
        if rec_off + 12 > buf.len() {
            break;
        }
        let platform_id = u16::from_be_bytes([buf[rec_off], buf[rec_off + 1]]);
        let encoding_id = u16::from_be_bytes([buf[rec_off + 2], buf[rec_off + 3]]);
        let name_id = u16::from_be_bytes([buf[rec_off + 6], buf[rec_off + 7]]);
        if name_id != 1 && name_id != 16 {
            continue;
        }
        let length = u16::from_be_bytes([buf[rec_off + 8], buf[rec_off + 9]]) as usize;
        let offset = u16::from_be_bytes([buf[rec_off + 10], buf[rec_off + 11]]) as usize;
        let start = string_offset.saturating_add(offset);
        let end = start.saturating_add(length);
        if end > buf.len() || length == 0 {
            continue;
        }
        let raw = &buf[start..end];
        let decoded = if platform_id == 0 || (platform_id == 3 && matches!(encoding_id, 1 | 10)) {
            let units: Vec<u16> = raw
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        } else if platform_id == 1 && encoding_id == 0 {
            raw.iter().map(|&b| b as char).collect()
        } else {
            continue;
        };
        let lower = decoded.trim().to_ascii_lowercase();
        if lower.is_empty() {
            continue;
        }
        let is_typo = name_id == 16;
        if let Some(existing) = families.iter_mut().find(|(f, _)| *f == lower) {
            existing.1 |= is_typo;
        } else {
            families.push((lower, is_typo));
        }
    }
    families
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    pub bold: bool,
    pub ch: char,
    pub size_quant: u32,
}

#[derive(Clone)]
pub struct CachedGlyph {
    pub metrics: fontdue::Metrics,
    pub bitmap: Arc<[u8]>,
}

thread_local! {
    static GLYPH_CACHE: RefCell<FxHashMap<GlyphKey, CachedGlyph>> =
        RefCell::new(FxHashMap::default());
}
const MAX_GLYPH_CACHE_SIZE: usize = 4096;

pub fn get_cached_glyph(bold: bool, ch: char, raster_px: f32) -> CachedGlyph {
    let size_quant = ((raster_px * 4.0).round() as u32).max(1);
    let key = GlyphKey {
        bold,
        ch,
        size_quant,
    };

    GLYPH_CACHE.with(|cell| {
        let mut map = cell.borrow_mut();
        if let Some(entry) = map.get(&key) {
            return entry.clone();
        }
        if map.len() >= MAX_GLYPH_CACHE_SIZE {
            map.clear();
        }
        let font_ref = if bold { font_bold() } else { font() };
        let actual_px = (size_quant as f32) * 0.25;
        let (metrics, raw_bitmap) = font_ref.rasterize(ch, actual_px);
        let entry = CachedGlyph {
            metrics,
            bitmap: Arc::from(raw_bitmap.into_boxed_slice()),
        };
        map.insert(key, entry.clone());
        entry
    })
}

pub fn text_width(s: &str, size: f64, bold: bool) -> f64 {
    text_width_styled(s, size, bold, false)
}

pub fn text_width_styled(s: &str, size: f64, bold: bool, mono: bool) -> f64 {
    let font_ref = match (bold, mono) {
        (false, false) => font(),
        (true, false) => font_bold(),
        (false, true) => font_mono(),
        (true, true) => font_mono_bold(),
    };
    let mut w = 0.0f32;
    for ch in s.chars() {
        let metrics = font_ref.metrics(ch, size as f32);
        w += metrics.advance_width;
    }
    w as f64
}

/// Measure a single line of text using the exact font resolved for `style`.
pub fn text_width_for_style(s: &str, size: f64, style: TextStyle<'_>) -> f64 {
    if s.is_empty() || size <= 0.0 {
        return 0.0;
    }
    let resolved = resolve_font(style.family, style.bold, style.fixed_width);
    let fallback = bundled_font(style.bold, style.is_monospace());
    let px = size as f32;
    let Some(primary_ref) = resolved.font_ref() else {
        return text_width_styled(s, size, style.bold, style.is_monospace());
    };
    let use_fixed_cells = style.fixed_width && !resolved.is_fixed_pitch();
    if use_fixed_cells {
        let cell_w = fixed_cell_advance(&primary_ref, px);
        return f64::from(cell_w) * (s.chars().count() as f64);
    }
    let primary_gm = primary_ref.glyph_metrics(Size::new(px), LocationRef::default());
    let primary_cmap = primary_ref.charmap();
    let fallback_ref = fallback.font_ref();
    let fallback_gm = fallback_ref
        .as_ref()
        .map(|f| f.glyph_metrics(Size::new(px), LocationRef::default()));
    let fallback_cmap = fallback_ref.as_ref().map(|f| f.charmap());

    let mut w = 0.0f32;
    for ch in s.chars() {
        if let Some(gid) = primary_cmap.map(u32::from(ch))
            && gid != GlyphId::NOTDEF
        {
            w += primary_gm.advance_width(gid).unwrap_or(0.0);
        } else if let (Some(fc), Some(fgm)) = (fallback_cmap.as_ref(), fallback_gm.as_ref()) {
            let gid = fc.map(u32::from(ch)).unwrap_or(GlyphId::NOTDEF);
            w += fgm.advance_width(gid).unwrap_or(0.0);
        } else {
            w += primary_gm.advance_width(GlyphId::NOTDEF).unwrap_or(0.0);
        }
    }
    f64::from(w)
}

/// Measure a multi-line text block `(max_line_width, total_height)` matching Vello rendering.
pub fn measure_text_block(s: &str, size: f64, style: TextStyle<'_>) -> (f64, f64) {
    let clean = strip_tags(s);
    let lines: Vec<&str> = clean.split('\n').collect();
    let num_lines = lines.len().max(1);
    let resolved = resolve_font(style.family, style.bold, style.fixed_width);
    let px = size.max(1.0) as f32;
    let line_height = resolved
        .font_ref()
        .map(|f| f64::from(font_line_metrics(&f, px).1))
        .unwrap_or(size * 1.2)
        .max(size * 1.2);
    let mut max_w = 0.0f64;
    for line in lines {
        let w = text_width_for_style(line, size, style);
        if w > max_w {
            max_w = w;
        }
    }
    (max_w.max(size * 2.0), (num_lines as f64) * line_height)
}

pub fn strip_tags(s: &str) -> Cow<'_, str> {
    if !s.contains('<') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        if ch == '<' {
            in_tag = true;
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag {
            out.push(ch);
        }
    }
    Cow::Owned(out)
}
