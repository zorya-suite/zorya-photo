use crate::focus::{compute_jpeg_preview_focus_score, FocusScore};
use crate::model::{
    normalize_extension, EmbeddedJpegPreviewInfo, FaceRegion, SelectionDecision, SelectionReport,
    SelectionXmpWriteSummary, SidecarWriteErrorEntry, XmpSummary,
};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Maximum bytes read from a single RAW file during metadata extraction (256 MiB).
pub const MAX_RAW_META_BYTES: u64 = 256 * 1024 * 1024;

/// Maximum bytes read from a single `.xmp` sidecar file (16 MiB).
pub const MAX_SIDECAR_XMP_BYTES: u64 = 16 * 1024 * 1024;

/// Known camera RAW file extensions checked for embedded preview and XMP metadata.
pub const RAW_EXTENSIONS: &[&str] = &[
    "cr3", "dng", "nef", "arw", "cr2", "raf", "orf", "rw2", "pef", "srw",
];

const JPEG_SOI: [u8; 2] = [0xFF, 0xD8];
const XPACKET_BEGIN: &[u8] = b"<?xpacket";
const XPACKET_END: &[u8] = b"<?xpacket end";
const XPACKET_CLOSE: &[u8] = b"?>";
const XMPMETA_BEGIN: &[u8] = b"<x:xmpmeta";
const XMPMETA_END: &[u8] = b"</x:xmpmeta>";

/// Extracted embedded JPEG preview payload read from a RAW byte stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddedJpegPreview {
    /// Byte offset of the JPEG SOI marker (`0xFF 0xD8`) within the source stream.
    pub offset: usize,
    /// Raw embedded JPEG bytes (inclusive of SOI and EOI markers).
    pub bytes: Vec<u8>,
}

const FNV1A_64_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_64_PRIME: u64 = 0x0000_0100_0000_01b3;

impl EmbeddedJpegPreview {
    /// Returns the length in bytes of the extracted JPEG preview.
    #[must_use]
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }

    /// Computes the deterministic 64-bit FNV-1a hash of the preview bytes.
    #[must_use]
    pub fn fnv1a_64_hash(&self) -> u64 {
        fnv1a_64(&self.bytes)
    }

    /// Returns lightweight serializable metadata without cloning the preview payload.
    #[must_use]
    pub fn summary(&self) -> EmbeddedJpegPreviewInfo {
        EmbeddedJpegPreviewInfo {
            offset: self.offset,
            byte_len: self.bytes.len(),
        }
    }
}

/// Computes a deterministic 64-bit FNV-1a hash over `bytes` with zero external dependencies.
#[must_use]
pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = FNV1A_64_OFFSET_BASIS;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV1A_64_PRIME);
    }
    hash
}

/// Read-only metadata extracted from a RAW file without decoding sensor data.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RawMetadata {
    pub jpeg_preview: Option<EmbeddedJpegPreview>,
    pub preview_hash: Option<u64>,
    pub focus_score: Option<FocusScore>,
    pub exif_datetime_original: Option<String>,
    pub xmp: Option<String>,
    pub xmp_summary: Option<XmpSummary>,
}

/// Read-only metadata loaded from a matching `<stem>.xmp` sidecar file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SidecarXmpMetadata {
    pub path: Option<std::path::PathBuf>,
    pub xmp: Option<String>,
    pub summary: Option<XmpSummary>,
}

/// Returns `true` if `ext` matches a known RAW file extension (case-insensitive).
#[must_use]
pub fn is_raw_extension(ext: &str) -> bool {
    let normalized = normalize_extension(ext);
    RAW_EXTENSIONS.contains(&normalized.as_str())
}

fn has_path_traversal_or_nul(path: &Path) -> bool {
    let raw = path.as_os_str().as_encoded_bytes();
    if raw.is_empty() || raw.contains(&0) {
        return true;
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return true;
    }
    raw.windows(3).any(|w| w == b"..\\") || raw.ends_with(b"\\..")
}

fn is_regular_non_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| {
        let ft = meta.file_type();
        ft.is_file() && !ft.is_symlink()
    })
}

fn open_isolated_regular_file_read_only(path: &Path) -> io::Result<File> {
    if has_path_traversal_or_nul(path) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "path traversal or invalid path rejected",
        ));
    }

    let sym_meta = fs::symlink_metadata(path)?;
    let ft = sym_meta.file_type();
    if ft.is_symlink() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "symlink rejected for isolated metadata read",
        ));
    }
    if !ft.is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "expected regular file for isolated metadata read",
        ));
    }

    let file = File::open(path)?;
    let file_meta = file.metadata()?;
    if !file_meta.is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "opened target is not a regular file",
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if sym_meta.dev() != file_meta.dev() || sym_meta.ino() != file_meta.ino() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "target file changed during open (possible symlink swap)",
            ));
        }
    }

    Ok(file)
}

fn read_bounded(file: File, max_bytes: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let limit = max_bytes.saturating_add(1);
    file.take(limit).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("file exceeds isolated read limit of {max_bytes} bytes"),
        ));
    }
    Ok(bytes)
}

/// Locates a matching `<stem>.xmp` sidecar file in the same directory as `raw_path`,
/// using exact `<stem>.xmp` first and falling back to case-insensitive stem and `.xmp`
/// extension matching.
///
/// Rejects paths containing traversal segments (`..`), NUL bytes, and symlink targets.
#[must_use]
pub fn find_sidecar_xmp_path(raw_path: &Path) -> Option<std::path::PathBuf> {
    if has_path_traversal_or_nul(raw_path) {
        return None;
    }

    let stem = raw_path.file_stem()?.to_str()?;
    let parent = raw_path.parent()?;

    let exact = raw_path.with_extension("xmp");
    if is_regular_non_symlink(&exact) {
        return Some(exact);
    }

    let entries = std::fs::read_dir(parent).ok()?;
    let target_stem = stem.to_ascii_lowercase();
    let mut matches: Vec<std::path::PathBuf> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            // entry.file_type() does not follow symlinks.
            let ft = entry.file_type().ok()?;
            if !ft.is_file() || ft.is_symlink() {
                return None;
            }
            let candidate = entry.path();
            let cand_ext = candidate.extension()?.to_str()?;
            if normalize_extension(cand_ext) != "xmp" {
                return None;
            }
            let cand_stem = candidate.file_stem()?.to_str()?;
            if cand_stem.to_ascii_lowercase() == target_stem {
                Some(candidate)
            } else {
                None
            }
        })
        .collect();

    matches.sort();
    matches.into_iter().next()
}

/// Loads and parses a matching `<stem>.xmp` sidecar file strictly read-only (`File::open`).
///
/// Rejects path traversal (`..`), NUL bytes, symlinks, non-regular files, sidecars that
/// resolve outside `raw_path`'s parent directory, and files larger than [`MAX_SIDECAR_XMP_BYTES`].
/// Returns empty `SidecarXmpMetadata` (`None` fields) if no valid sidecar exists, or if it is
/// empty, unreadable, or invalid UTF-8.
#[must_use]
pub fn extract_sidecar_xmp_for_raw(raw_path: &Path) -> SidecarXmpMetadata {
    let Some(sidecar_path) = find_sidecar_xmp_path(raw_path) else {
        return SidecarXmpMetadata::default();
    };

    let Some(parent) = raw_path.parent() else {
        return SidecarXmpMetadata::default();
    };
    let parent_dir = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };

    let (Ok(canon_parent), Ok(canon_sidecar)) = (
        fs::canonicalize(parent_dir),
        fs::canonicalize(&sidecar_path),
    ) else {
        return SidecarXmpMetadata::default();
    };
    if canon_sidecar.parent() != Some(canon_parent.as_path()) {
        return SidecarXmpMetadata::default();
    }

    let Ok(file) = open_isolated_regular_file_read_only(&sidecar_path) else {
        return SidecarXmpMetadata::default();
    };
    let Ok(bytes) = read_bounded(file, MAX_SIDECAR_XMP_BYTES) else {
        return SidecarXmpMetadata::default();
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return SidecarXmpMetadata::default();
    };
    if text.trim().is_empty() {
        return SidecarXmpMetadata::default();
    }

    let summary = parse_xmp_summary(&text);
    SidecarXmpMetadata {
        path: Some(sidecar_path),
        xmp: Some(text),
        summary,
    }
}

/// Extracts an embedded JPEG preview and embedded XMP packet from a file opened strictly read-only.
///
/// Rejects path traversal (`..`), NUL bytes, symlinks, non-regular files, and files larger than
/// [`MAX_RAW_META_BYTES`]. No RAW sensor decoding or file mutation is performed.
pub fn extract_raw_metadata_from_file(path: &Path) -> std::io::Result<RawMetadata> {
    let file = open_isolated_regular_file_read_only(path)?;
    let bytes = read_bounded(file, MAX_RAW_META_BYTES)?;
    Ok(extract_raw_metadata_from_bytes(&bytes))
}

/// Extracts metadata from `path` strictly confined within `root`.
///
/// Rejects path traversal (`..`), NUL bytes, symlinks, non-regular files, paths that resolve
/// outside `root`, and files larger than [`MAX_RAW_META_BYTES`].
pub fn extract_raw_metadata_from_file_in_root(
    root: &Path,
    path: &Path,
) -> std::io::Result<RawMetadata> {
    if has_path_traversal_or_nul(root) || has_path_traversal_or_nul(path) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "path traversal or invalid path rejected",
        ));
    }

    let canon_root = fs::canonicalize(root)?;
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };

    let file = open_isolated_regular_file_read_only(&candidate)?;
    let canon_candidate = fs::canonicalize(&candidate)?;
    if !canon_candidate.starts_with(&canon_root) {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "path escapes configured root directory",
        ));
    }

    let bytes = read_bounded(file, MAX_RAW_META_BYTES)?;
    Ok(extract_raw_metadata_from_bytes(&bytes))
}

/// Extracts an embedded JPEG preview and embedded XMP packet from an in-memory byte slice.
#[must_use]
pub fn extract_raw_metadata_from_bytes(bytes: &[u8]) -> RawMetadata {
    let jpeg_preview = extract_embedded_jpeg_preview(bytes);
    let preview_hash = jpeg_preview
        .as_ref()
        .map(EmbeddedJpegPreview::fnv1a_64_hash);
    let focus_score = jpeg_preview
        .as_ref()
        .and_then(|preview| compute_jpeg_preview_focus_score(&preview.bytes));
    let exif_datetime_original = jpeg_preview
        .as_ref()
        .and_then(|preview| extract_exif_datetime_original_from_jpeg(&preview.bytes));
    let xmp = extract_embedded_xmp(bytes);
    let xmp_summary = xmp.as_deref().and_then(parse_xmp_summary);
    RawMetadata {
        jpeg_preview,
        preview_hash,
        focus_score,
        exif_datetime_original,
        xmp,
        xmp_summary,
    }
}

/// Extracts EXIF `DateTimeOriginal` (`0x9003` in ExifIFD `0x8769`), falling back to
/// IFD0 `DateTime` (`0x0132`), from an embedded JPEG byte stream.
///
/// Supports both little-endian (`II`) and big-endian (`MM`) TIFF headers with strict
/// bounds checking. Returns `None` gracefully on missing, truncated, or malformed EXIF.
#[must_use]
pub fn extract_exif_datetime_original_from_jpeg(jpeg_bytes: &[u8]) -> Option<String> {
    if jpeg_bytes.len() < 4 || jpeg_bytes[0] != 0xFF || jpeg_bytes[1] != 0xD8 {
        return None;
    }

    let mut i = 2usize;
    while i < jpeg_bytes.len() {
        if jpeg_bytes[i] != 0xFF {
            return None;
        }
        while i < jpeg_bytes.len() && jpeg_bytes[i] == 0xFF {
            i += 1;
        }
        let marker = *jpeg_bytes.get(i)?;
        i += 1;

        match marker {
            0xD9 | 0xDA | 0x00 => return None,
            0x01 | 0xD0..=0xD7 => {}
            0xE1 => {
                let seg_end = skip_segment_body(jpeg_bytes, i)?;
                let payload = jpeg_bytes.get(i + 2..seg_end)?;
                if let Some(tiff) = payload.strip_prefix(b"Exif\0\0") {
                    if let Some(dt) = parse_exif_datetime_from_tiff(tiff) {
                        return Some(dt);
                    }
                }
                i = seg_end;
            }
            _ => {
                i = skip_segment_body(jpeg_bytes, i)?;
            }
        }
    }

    None
}

fn parse_exif_datetime_from_tiff(tiff: &[u8]) -> Option<String> {
    if tiff.len() < 8 {
        return None;
    }
    let is_le = match tiff.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };

    if read_u16(tiff, 2, is_le)? != 42 {
        return None;
    }
    let ifd0_offset = usize::try_from(read_u32(tiff, 4, is_le)?).ok()?;
    if ifd0_offset < 8 || ifd0_offset >= tiff.len() {
        return None;
    }

    let mut exif_ifd_offset: Option<usize> = None;
    let mut ifd0_datetime: Option<String> = None;
    // PT-BR: Captura opcional de fração de segundo (SubSecTime 0x9290) para precisão em milissegundos.
    // EN-GB: Optional sub-second fraction (SubSecTime 0x9290) for millisecond precision.
    // AI-CTX: Appended as `.mmm` only when valid ASCII digits are present; preserves second-level output otherwise.
    let mut ifd0_subsec: Option<String> = None;

    let count = usize::from(read_u16(tiff, ifd0_offset, is_le)?);
    let entries_start = ifd0_offset.checked_add(2)?;

    for idx in 0..count {
        let entry_off = entries_start.checked_add(idx.checked_mul(12)?)?;
        let tag = read_u16(tiff, entry_off, is_le)?;
        let field_type = read_u16(tiff, entry_off + 2, is_le)?;
        let value_count = usize::try_from(read_u32(tiff, entry_off + 4, is_le)?).ok()?;

        if tag == 0x8769 && (field_type == 4 || field_type == 13) && value_count == 1 {
            let off = usize::try_from(read_u32(tiff, entry_off + 8, is_le)?).ok()?;
            if off >= 8 && off < tiff.len() {
                exif_ifd_offset = Some(off);
            }
        } else if tag == 0x0132 && field_type == 2 && ifd0_datetime.is_none() {
            ifd0_datetime = read_tiff_ascii(tiff, entry_off + 8, value_count, is_le);
        } else if tag == 0x9290 && field_type == 2 && ifd0_subsec.is_none() {
            ifd0_subsec = read_tiff_ascii(tiff, entry_off + 8, value_count, is_le);
        }
    }

    if let Some(exif_off) = exif_ifd_offset {
        let exif_count = usize::from(read_u16(tiff, exif_off, is_le)?);
        let exif_entries_start = exif_off.checked_add(2)?;
        let mut dt_orig: Option<String> = None;
        let mut subsec_orig: Option<String> = None;
        let mut exif_subsec: Option<String> = None;
        for idx in 0..exif_count {
            let entry_off = exif_entries_start.checked_add(idx.checked_mul(12)?)?;
            let tag = read_u16(tiff, entry_off, is_le)?;
            let field_type = read_u16(tiff, entry_off + 2, is_le)?;
            let value_count = usize::try_from(read_u32(tiff, entry_off + 4, is_le)?).ok()?;
            if tag == 0x9003 && field_type == 2 && dt_orig.is_none() {
                dt_orig = read_tiff_ascii(tiff, entry_off + 8, value_count, is_le);
            } else if tag == 0x9291 && field_type == 2 && subsec_orig.is_none() {
                subsec_orig = read_tiff_ascii(tiff, entry_off + 8, value_count, is_le);
            } else if tag == 0x9290 && field_type == 2 && exif_subsec.is_none() {
                exif_subsec = read_tiff_ascii(tiff, entry_off + 8, value_count, is_le);
            }
        }
        if let Some(dt) = dt_orig {
            if let Some(ms) = subsec_orig.as_deref().and_then(normalize_subsec_to_millis) {
                return Some(format!("{dt}.{ms:03}"));
            }
            return Some(dt);
        }
        if ifd0_subsec.is_none() {
            ifd0_subsec = exif_subsec;
        }
    }

    ifd0_datetime.map(|dt| {
        if let Some(ms) = ifd0_subsec.as_deref().and_then(normalize_subsec_to_millis) {
            format!("{dt}.{ms:03}")
        } else {
            dt
        }
    })
}

// PT-BR: Normaliza uma string EXIF de fração de segundo para milissegundos inteiros (0..=999).
// EN-GB: Normalises an EXIF sub-second string to integer milliseconds (0..=999).
// AI-CTX: Leading ASCII digits only ("5" -> 500, "25" -> 250, "123" -> 123, "1239" -> 123); empty/non-digit returns None.
fn normalize_subsec_to_millis(raw: &str) -> Option<u16> {
    let digits: String = raw
        .trim()
        .chars()
        .take_while(char::is_ascii_digit)
        .take(3)
        .collect();
    if digits.is_empty() {
        return None;
    }
    let value = digits.parse::<u16>().ok()?;
    let ms = match digits.len() {
        1 => value * 100,
        2 => value * 10,
        _ => value,
    };
    Some(ms)
}

fn read_tiff_ascii(
    tiff: &[u8],
    value_or_offset_pos: usize,
    count: usize,
    is_le: bool,
) -> Option<String> {
    if count == 0 {
        return None;
    }
    let slice = if count <= 4 {
        tiff.get(value_or_offset_pos..value_or_offset_pos.checked_add(count)?)?
    } else {
        let offset = usize::try_from(read_u32(tiff, value_or_offset_pos, is_le)?).ok()?;
        let end = offset.checked_add(count)?;
        tiff.get(offset..end)?
    };
    let trimmed_bytes = match slice.iter().position(|&b| b == 0) {
        Some(nul) => slice.get(..nul)?,
        None => slice,
    };
    let text = std::str::from_utf8(trimmed_bytes).ok()?.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_owned())
    }
}

fn read_u16(bytes: &[u8], offset: usize, is_le: bool) -> Option<u16> {
    let b0 = *bytes.get(offset)?;
    let b1 = *bytes.get(offset.checked_add(1)?)?;
    Some(if is_le {
        u16::from_le_bytes([b0, b1])
    } else {
        u16::from_be_bytes([b0, b1])
    })
}

fn read_u32(bytes: &[u8], offset: usize, is_le: bool) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let s = bytes.get(offset..end)?;
    let arr = [s[0], s[1], s[2], s[3]];
    Some(if is_le {
        u32::from_le_bytes(arr)
    } else {
        u32::from_be_bytes(arr)
    })
}

/// Scans `bytes` for valid embedded JPEG preview streams and returns the largest one found.
///
/// Returns `None` when no complete, structurally valid JPEG stream is present.
#[must_use]
pub fn extract_embedded_jpeg_preview(bytes: &[u8]) -> Option<EmbeddedJpegPreview> {
    let mut best: Option<(usize, usize)> = None;
    let mut search_from = 0usize;

    while let Some(rel) = find_subslice(&bytes[search_from..], &JPEG_SOI) {
        let soi = search_from + rel;
        // Require a JPEG marker prefix immediately after SOI to reduce false positives.
        let has_marker_after_soi = bytes
            .get(soi + 2)
            .zip(bytes.get(soi + 3))
            .is_some_and(|(&prefix, &marker)| prefix == 0xFF && marker != 0x00 && marker != 0xFF);

        if has_marker_after_soi {
            if let Some(end) = find_jpeg_end(bytes, soi) {
                let len = end - soi;
                if best.is_none_or(|(_, best_len)| len > best_len) {
                    best = Some((soi, end - soi));
                }
                search_from = end;
                continue;
            }
        }

        search_from = soi + 2;
    }

    best.map(|(offset, len)| EmbeddedJpegPreview {
        offset,
        bytes: bytes[offset..offset + len].to_vec(),
    })
}

/// Walks JPEG markers starting at `soi` and returns the exclusive end index right after EOI.
fn find_jpeg_end(bytes: &[u8], soi: usize) -> Option<usize> {
    let mut i = soi.checked_add(2)?;

    while i < bytes.len() {
        // Expect marker prefix byte 0xFF; skip fill bytes.
        if bytes[i] != 0xFF {
            return None;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        let marker = *bytes.get(i)?;
        i += 1;

        match marker {
            // End of Image.
            0xD9 => return Some(i),
            // Nested/unexpected SOI or byte-stuffed 0x00 before scan data.
            0xD8 | 0x00 => return None,
            // Standalone markers with no payload length.
            0x01 | 0xD0..=0xD7 => {}
            // Start of Scan: skip header, then scan entropy-coded data until EOI or next marker.
            0xDA => {
                i = skip_segment_body(bytes, i)?;
                while i < bytes.len() {
                    let rel_ff = bytes[i..].iter().position(|&b| b == 0xFF)?;
                    let marker_start = i + rel_ff;
                    let mut j = marker_start;
                    while j < bytes.len() && bytes[j] == 0xFF {
                        j += 1;
                    }
                    let next_marker = *bytes.get(j)?;
                    match next_marker {
                        // Stuffed literal 0xFF byte or restart marker inside entropy data.
                        0x00 | 0xD0..=0xD7 => {
                            i = j + 1;
                        }
                        // End of Image.
                        0xD9 => {
                            return Some(j + 1);
                        }
                        // Another JPEG marker (e.g., progressive multi-scan): let outer loop handle it.
                        _ => {
                            i = marker_start;
                            break;
                        }
                    }
                }
            }
            // All other variable-length JPEG segments carry a 2-byte big-endian length.
            _ => {
                i = skip_segment_body(bytes, i)?;
            }
        }
    }

    None
}

fn skip_segment_body(bytes: &[u8], len_offset: usize) -> Option<usize> {
    let hi = *bytes.get(len_offset)?;
    let lo = *bytes.get(len_offset + 1)?;
    let seg_len = usize::from(u16::from_be_bytes([hi, lo]));
    if seg_len < 2 {
        return None;
    }
    let next = len_offset.checked_add(seg_len)?;
    if next > bytes.len() {
        return None;
    }
    Some(next)
}

/// Scans `bytes` for an embedded XMP packet (`<?xpacket` ... `<?xpacket end...?>`)
/// or fallback `<x:xmpmeta` ... `</x:xmpmeta>` block, validating UTF-8 safely.
#[must_use]
pub fn extract_embedded_xmp(bytes: &[u8]) -> Option<String> {
    if let Some(start) = find_subslice(bytes, XPACKET_BEGIN) {
        let rest = &bytes[start..];
        let end_rel = find_subslice(rest, XPACKET_END)?;
        let after_end_rel = end_rel + XPACKET_END.len();
        let close_rel = find_subslice(&rest[after_end_rel..], XPACKET_CLOSE)?;
        let end = start + after_end_rel + close_rel + XPACKET_CLOSE.len();
        let packet = std::str::from_utf8(bytes.get(start..end)?).ok()?;
        return Some(packet.to_owned());
    }

    if let Some(start) = find_subslice(bytes, XMPMETA_BEGIN) {
        let rest = &bytes[start..];
        let close_rel = find_subslice(rest, XMPMETA_END)?;
        let end = start + close_rel + XMPMETA_END.len();
        let packet = std::str::from_utf8(bytes.get(start..end)?).ok()?;
        return Some(packet.to_owned());
    }

    None
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Parses basic read-only XMP culling and descriptive fields (`xmp:Rating`, `xmp:Label`,
/// `dc:title`, `dc:subject`) from an extracted XMP packet string.
///
/// Returns `None` when none of the recognized fields are present or valid.
#[must_use]
pub fn parse_xmp_summary(xmp: &str) -> Option<XmpSummary> {
    let rating = extract_xml_attr(xmp, "xmp:Rating")
        .or_else(|| extract_xml_element_text(xmp, "xmp:Rating"))
        .and_then(|value| value.parse::<i8>().ok());

    let label =
        extract_xml_attr(xmp, "xmp:Label").or_else(|| extract_xml_element_text(xmp, "xmp:Label"));

    let title = extract_rdf_list_items(xmp, "dc:title")
        .into_iter()
        .next()
        .or_else(|| extract_xml_element_text(xmp, "dc:title").filter(|text| !text.contains('<')));

    let subjects = extract_rdf_list_items(xmp, "dc:subject");

    let summary = XmpSummary {
        rating,
        label,
        title,
        subjects,
    };

    if summary.is_empty() {
        None
    } else {
        Some(summary)
    }
}

fn extract_xml_attr(xml: &str, attr_name: &str) -> Option<String> {
    let mut search_from = 0usize;
    while let Some(rel) = xml.get(search_from..)?.find(attr_name) {
        let start = search_from + rel;
        let preceded_by_ws = xml
            .get(..start)
            .and_then(|prefix| prefix.chars().next_back())
            .is_some_and(char::is_whitespace);

        let after_name = start + attr_name.len();
        if preceded_by_ws {
            if let Some(rest) = xml.get(after_name..) {
                let after_ws = rest.trim_start_matches(char::is_whitespace);
                if let Some(after_eq) = after_ws.strip_prefix('=') {
                    let after_eq_ws = after_eq.trim_start_matches(char::is_whitespace);
                    let mut chars = after_eq_ws.chars();
                    if let Some(quote @ ('"' | '\'')) = chars.next() {
                        let content = chars.as_str();
                        let end = content.find(quote)?;
                        let value = unescape_xml_entities(content.get(..end)?.trim());
                        return if value.is_empty() { None } else { Some(value) };
                    }
                }
            }
        }

        search_from = after_name;
    }

    None
}

fn extract_xml_element_text(xml: &str, tag_name: &str) -> Option<String> {
    let inner = extract_xml_element_inner(xml, tag_name)?;
    let value = unescape_xml_entities(inner.trim());
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

fn extract_xml_element_inner<'a>(xml: &'a str, tag_name: &str) -> Option<&'a str> {
    let open_prefix = format!("<{tag_name}");
    let close_tag = format!("</{tag_name}>");
    let mut search_from = 0usize;

    while let Some(rel) = xml.get(search_from..)?.find(&open_prefix) {
        let start = search_from + rel;
        let after_name = start + open_prefix.len();
        let rest = xml.get(after_name..)?;
        let next_char = rest.chars().next()?;

        if next_char == '>' || next_char.is_whitespace() {
            let tag_close_rel = rest.find('>')?;
            let open_tag_body = rest.get(..tag_close_rel)?;
            if !open_tag_body.trim_end().ends_with('/') {
                let body_start = after_name + tag_close_rel + 1;
                let body_rest = xml.get(body_start..)?;
                let close_rel = body_rest.find(&close_tag)?;
                return body_rest.get(..close_rel);
            }
        }

        search_from = after_name;
    }

    None
}

fn extract_rdf_list_items(xml: &str, container_tag: &str) -> Vec<String> {
    let Some(container) = extract_xml_element_inner(xml, container_tag) else {
        return Vec::new();
    };

    let mut items = Vec::new();
    let mut cursor = 0usize;

    while let Some(rel) = container.get(cursor..).and_then(|s| s.find("<rdf:li")) {
        let start = cursor + rel;
        let after_name = start + "<rdf:li".len();
        let Some(rest) = container.get(after_name..) else {
            break;
        };
        let Some(next_char) = rest.chars().next() else {
            break;
        };

        if next_char == '>' || next_char.is_whitespace() {
            let Some(tag_close_rel) = rest.find('>') else {
                break;
            };
            let Some(open_tag_body) = rest.get(..tag_close_rel) else {
                break;
            };
            if open_tag_body.trim_end().ends_with('/') {
                cursor = after_name + tag_close_rel + 1;
                continue;
            }
            let body_start = after_name + tag_close_rel + 1;
            let Some(body_rest) = container.get(body_start..) else {
                break;
            };
            let Some(close_rel) = body_rest.find("</rdf:li>") else {
                break;
            };
            if let Some(raw_item) = body_rest.get(..close_rel) {
                let trimmed = raw_item.trim();
                if !trimmed.is_empty() {
                    items.push(unescape_xml_entities(trimmed));
                }
            }
            cursor = body_start + close_rel + "</rdf:li>".len();
        } else {
            cursor = after_name;
        }
    }

    items
}

fn unescape_xml_entities(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Builds a safe, deterministic `<stem>_preview.jpg` filename from `source_path`.
///
/// Rejects paths containing traversal segments (`..`) or NUL bytes, and replaces any
/// path separators or NUL bytes in the stem with `_` so the resulting filename is always
/// a single relative path component.
#[must_use]
pub fn preview_export_filename(source_path: &Path) -> Option<String> {
    if has_path_traversal_or_nul(source_path) {
        return None;
    }
    let raw_stem = source_path.file_stem()?.to_string_lossy();
    let sanitized: String = raw_stem
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | '\0' => '_',
            other => other,
        })
        .collect();
    let trimmed = sanitized.trim_matches('.');
    if trimmed.is_empty() {
        return None;
    }
    let filename = format!("{trimmed}_preview.jpg");
    let mut components = Path::new(&filename).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Some(filename),
        _ => None,
    }
}

/// Plans the destination path inside `output_dir` for an exported preview.
///
/// Rejects traversal segments (`..`) or NUL bytes in either `source_path` or `output_dir`.
#[must_use]
pub fn plan_preview_export_path(
    source_path: &Path,
    output_dir: &Path,
) -> Option<std::path::PathBuf> {
    if has_path_traversal_or_nul(output_dir) {
        return None;
    }
    preview_export_filename(source_path).map(|name| output_dir.join(name))
}

/// Parses normalized `mwg-rs:Regions` face regions (`mwg-rs:Type="Face"` and
/// `stArea:x/y/w/h` in `0.0..=1.0`, with `w > 0.0` and `h > 0.0`) from an XMP packet.
///
/// Malformed, non-normalized (`stArea:unit != "normalized"`), or out-of-range
/// regions are skipped gracefully without panicking.
#[must_use]
pub fn parse_mwg_face_regions(xmp: &str) -> Vec<FaceRegion> {
    let region_scope = extract_xml_element_inner(xmp, "mwg-rs:Regions").unwrap_or(xmp);
    let mut regions = Vec::new();
    let mut cursor = 0usize;

    while let Some(rel) = region_scope.get(cursor..).and_then(|s| s.find("<rdf:li")) {
        let start = cursor + rel;
        let after_name = start + "<rdf:li".len();
        let Some(rest) = region_scope.get(after_name..) else {
            break;
        };
        let Some(next_char) = rest.chars().next() else {
            break;
        };

        if next_char != '>' && !next_char.is_whitespace() {
            cursor = after_name;
            continue;
        }

        let Some(tag_close_rel) = rest.find('>') else {
            break;
        };
        let Some(open_tag_body) = rest.get(..tag_close_rel) else {
            break;
        };

        let (block, next_cursor) = if open_tag_body.trim_end().ends_with('/') {
            let end = after_name + tag_close_rel + 1;
            let Some(slice) = region_scope.get(start..end) else {
                break;
            };
            (slice, end)
        } else {
            let body_start = after_name + tag_close_rel + 1;
            let Some(body_rest) = region_scope.get(body_start..) else {
                break;
            };
            let Some(close_rel) = body_rest.find("</rdf:li>") else {
                break;
            };
            let end = body_start + close_rel + "</rdf:li>".len();
            let Some(slice) = region_scope.get(start..end) else {
                break;
            };
            (slice, end)
        };

        cursor = next_cursor;

        if let Some(face) = parse_single_mwg_face_block(block) {
            regions.push(face);
        }
    }

    regions
}

fn parse_single_mwg_face_block(block: &str) -> Option<FaceRegion> {
    let region_type = extract_xml_attr(block, "mwg-rs:Type")
        .or_else(|| extract_xml_element_text(block, "mwg-rs:Type"))?;
    if !region_type.trim().eq_ignore_ascii_case("face") {
        return None;
    }

    if let Some(unit) = extract_xml_attr(block, "stArea:unit")
        .or_else(|| extract_xml_element_text(block, "stArea:unit"))
    {
        if !unit.trim().eq_ignore_ascii_case("normalized") {
            return None;
        }
    }

    let x = parse_unit_f64(block, "stArea:x")?;
    let y = parse_unit_f64(block, "stArea:y")?;
    let w = parse_unit_f64(block, "stArea:w")?;
    let h = parse_unit_f64(block, "stArea:h")?;

    if !(0.0..=1.0).contains(&x)
        || !(0.0..=1.0).contains(&y)
        || !(w > 0.0 && w <= 1.0)
        || !(h > 0.0 && h <= 1.0)
    {
        return None;
    }

    Some(FaceRegion { x, y, w, h })
}

fn parse_unit_f64(block: &str, key: &str) -> Option<f64> {
    let raw = extract_xml_attr(block, key).or_else(|| extract_xml_element_text(block, key))?;
    let val = raw.trim().parse::<f64>().ok()?;
    if val.is_finite() {
        Some(val)
    } else {
        None
    }
}

/// Errors produced when atomically writing an XMP sidecar file.
#[derive(Debug)]
pub enum XmpWriteError {
    InvalidTargetPath(PathBuf),
    TargetAlreadyExists(PathBuf),
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl fmt::Display for XmpWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTargetPath(path) => {
                write!(
                    f,
                    "invalid sidecar XMP target path (expected <stem>.xmp): {}",
                    path.display()
                )
            }
            Self::TargetAlreadyExists(path) => {
                write!(
                    f,
                    "sidecar XMP target already exists and overwrite is disabled: {}",
                    path.display()
                )
            }
            Self::Io { path, source } => {
                write!(f, "I/O error writing sidecar {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for XmpWriteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::InvalidTargetPath(_) | Self::TargetAlreadyExists(_) => None,
        }
    }
}

/// Escapes special XML characters (`&`, `<`, `>`, `"`, `'`) for safe attribute and element text.
#[must_use]
pub fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// Builds a well-formed XMP packet string from [`XmpSummary`] fields with XML escaping.
#[must_use]
pub fn build_xmp_packet(summary: &XmpSummary) -> String {
    build_xmp_packet_with_selection(Some(summary), None)
}

/// Builds a well-formed XMP packet string recording a [`SelectionDecision`] (and optional
/// [`XmpSummary`] fields) using the `zorya:` namespace (`zorya:decision` and, for rejects,
/// `zorya:rejectionReasons` as an `rdf:Seq` of reason codes). All interpolated values are
/// XML-escaped.
#[must_use]
pub fn build_selection_xmp_packet(
    summary: Option<&XmpSummary>,
    decision: &SelectionDecision,
) -> String {
    build_xmp_packet_with_selection(summary, Some(decision))
}

fn build_xmp_packet_with_selection(
    summary: Option<&XmpSummary>,
    decision: Option<&SelectionDecision>,
) -> String {
    let mut attrs = String::new();
    let mut namespaces = String::from(
        r#"xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/""#,
    );

    if let Some(summary) = summary {
        if let Some(rating) = summary.rating {
            attrs.push_str(&format!(r#" xmp:Rating="{rating}""#));
        }
        if let Some(label) = summary.label.as_deref() {
            attrs.push_str(&format!(r#" xmp:Label="{}""#, escape_xml(label)));
        }
    }

    let mut body = String::new();
    if let Some(summary) = summary {
        if let Some(title) = summary.title.as_deref() {
            body.push_str(&format!(
                "\n      <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>",
                escape_xml(title)
            ));
        }
        if !summary.subjects.is_empty() {
            body.push_str("\n      <dc:subject><rdf:Bag>");
            for subject in &summary.subjects {
                body.push_str(&format!("<rdf:li>{}</rdf:li>", escape_xml(subject)));
            }
            body.push_str("</rdf:Bag></dc:subject>");
        }
    }

    if let Some(decision) = decision {
        namespaces.push_str(r#" xmlns:zorya="http://ns.zorya-suite.org/photo/1.0/""#);
        let decision_str = match decision {
            SelectionDecision::Keep => "Keep",
            SelectionDecision::Reject(_) => "Reject",
        };
        attrs.push_str(&format!(
            r#" zorya:decision="{}""#,
            escape_xml(decision_str)
        ));

        if let SelectionDecision::Reject(reasons) = decision {
            if !reasons.is_empty() {
                body.push_str("\n      <zorya:rejectionReasons><rdf:Seq>");
                for reason in reasons {
                    body.push_str(&format!("<rdf:li>{}</rdf:li>", escape_xml(reason.code())));
                }
                body.push_str("</rdf:Seq></zorya:rejectionReasons>");
            }
        }
    }

    if body.is_empty() {
        format!(
            "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n  \
<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n    \
<rdf:Description {namespaces}{attrs}/>\n  \
</rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>\n"
        )
    } else {
        format!(
            "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n  \
<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n    \
<rdf:Description {namespaces}{attrs}>{body}\n    \
</rdf:Description>\n  \
</rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>\n"
        )
    }
}

/// Atomically writes `xmp_content` to `sidecar_path` (must have a `.xmp` extension).
///
/// - When `overwrite` is `false`, refuses to overwrite if `sidecar_path` already exists,
///   returning [`XmpWriteError::TargetAlreadyExists`].
/// - Writes the full payload to a unique temporary file in the **same directory** as
///   `sidecar_path` (`create_new(true)`), flushes and calls `sync_all()`, then atomically
///   renames (`fs::rename`) over `sidecar_path`.
/// - On any error, removes the temporary file best-effort so no partial target remains.
pub fn write_sidecar_xmp_atomic(
    sidecar_path: &Path,
    xmp_content: &str,
    overwrite: bool,
) -> Result<(), XmpWriteError> {
    if has_path_traversal_or_nul(sidecar_path) {
        return Err(XmpWriteError::InvalidTargetPath(sidecar_path.to_path_buf()));
    }

    let ext = sidecar_path
        .extension()
        .and_then(|e| e.to_str())
        .map(normalize_extension);
    if ext.as_deref() != Some("xmp") {
        return Err(XmpWriteError::InvalidTargetPath(sidecar_path.to_path_buf()));
    }

    let file_name = sidecar_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| XmpWriteError::InvalidTargetPath(sidecar_path.to_path_buf()))?;

    let parent = match sidecar_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };

    match fs::symlink_metadata(sidecar_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(XmpWriteError::InvalidTargetPath(sidecar_path.to_path_buf()));
            }
            if !overwrite {
                return Err(XmpWriteError::TargetAlreadyExists(
                    sidecar_path.to_path_buf(),
                ));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(source) => {
            return Err(XmpWriteError::Io {
                path: sidecar_path.to_path_buf(),
                source,
            });
        }
    }

    let seq = TEMP_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!("{file_name}.tmp.{}.{seq}", std::process::id()));

    let result = (|| -> Result<(), XmpWriteError> {
        let mut tmp_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|source| XmpWriteError::Io {
                path: tmp_path.clone(),
                source,
            })?;

        tmp_file
            .write_all(xmp_content.as_bytes())
            .map_err(|source| XmpWriteError::Io {
                path: tmp_path.clone(),
                source,
            })?;
        tmp_file.flush().map_err(|source| XmpWriteError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        tmp_file.sync_all().map_err(|source| XmpWriteError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        drop(tmp_file);

        fs::rename(&tmp_path, sidecar_path).map_err(|source| XmpWriteError::Io {
            path: sidecar_path.to_path_buf(),
            source,
        })?;

        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }

    result
}

/// Plans `<stem>.xmp` for `raw_path` and atomically writes `xmp_content` without touching `raw_path`.
pub fn write_sidecar_xmp_for_raw_atomic(
    raw_path: &Path,
    xmp_content: &str,
    overwrite: bool,
) -> Result<PathBuf, XmpWriteError> {
    if has_path_traversal_or_nul(raw_path) || raw_path.file_stem().is_none() {
        return Err(XmpWriteError::InvalidTargetPath(raw_path.to_path_buf()));
    }
    let sidecar_path = raw_path.with_extension("xmp");
    write_sidecar_xmp_atomic(&sidecar_path, xmp_content, overwrite)?;
    Ok(sidecar_path)
}

/// Atomically writes one `<stem>.xmp` sidecar per evaluated candidate in `report` recording its
/// selection decision (`zorya:decision`) and, for rejects, `zorya:rejectionReasons`.
///
/// Safety guarantees:
/// - Never modifies or rewrites the original RAW/image file.
/// - When `overwrite` is `false`, never overwrites an existing `<stem>.xmp` (matched
///   case-insensitively via [`find_sidecar_xmp_path`]); existing sidecars are skipped and
///   counted in `skipped_existing`.
/// - When `overwrite` is `true` and `<stem>.xmp` already exists:
///   1. Checks `<stem>.xmp.bak` in the same directory; if it already exists, skips the file
///      entirely (never clobbers a backup) and counts `skipped_backup_exists`.
///   2. Copies the existing sidecar bytes into `<stem>.xmp.bak` (`create_new(true)` + flush +
///      `sync_all`). If backup creation fails, skips overwriting and counts an error.
///   3. Only after a successful backup, atomically writes the new selection packet over the
///      existing sidecar (`overwrite = true`) and counts `overwritten`.
/// - Per-file write errors are collected non-fatally in `errors` / `error_details`.
#[must_use]
pub fn write_selection_sidecars(
    report: &SelectionReport,
    overwrite: bool,
) -> SelectionXmpWriteSummary {
    let mut summary = SelectionXmpWriteSummary::default();

    for item in &report.items {
        let raw_path = &item.candidate.path;
        let existing_sidecar = find_sidecar_xmp_path(raw_path).or_else(|| {
            let exact = raw_path.with_extension("xmp");
            if exact.exists() {
                Some(exact)
            } else {
                None
            }
        });

        let packet =
            build_selection_xmp_packet(item.candidate.effective_xmp_summary(), &item.decision);

        if let Some(existing_path) = existing_sidecar {
            if !overwrite {
                summary.skipped_existing += 1;
                continue;
            }

            let backup_path = raw_path.with_extension("xmp.bak");
            if backup_path.exists() {
                summary.skipped_backup_exists += 1;
                continue;
            }

            match backup_existing_sidecar(&existing_path, &backup_path) {
                Ok(()) => {}
                Err(BackupError::BackupAlreadyExists) => {
                    summary.skipped_backup_exists += 1;
                    continue;
                }
                Err(BackupError::Io(err)) => {
                    summary.errors += 1;
                    summary.error_details.push(SidecarWriteErrorEntry {
                        path: raw_path.clone(),
                        message: format!(
                            "failed to back up {} to {}: {err}",
                            existing_path.display(),
                            backup_path.display()
                        ),
                    });
                    continue;
                }
            }

            match write_sidecar_xmp_atomic(&existing_path, &packet, true) {
                Ok(()) => summary.overwritten += 1,
                Err(err) => {
                    summary.errors += 1;
                    summary.error_details.push(SidecarWriteErrorEntry {
                        path: raw_path.clone(),
                        message: err.to_string(),
                    });
                }
            }
            continue;
        }

        match write_sidecar_xmp_for_raw_atomic(raw_path, &packet, false) {
            Ok(_) => summary.written += 1,
            Err(XmpWriteError::TargetAlreadyExists(_)) => summary.skipped_existing += 1,
            Err(err) => {
                summary.errors += 1;
                summary.error_details.push(SidecarWriteErrorEntry {
                    path: raw_path.clone(),
                    message: err.to_string(),
                });
            }
        }
    }

    summary
}

enum BackupError {
    BackupAlreadyExists,
    Io(std::io::Error),
}

fn backup_existing_sidecar(existing_path: &Path, backup_path: &Path) -> Result<(), BackupError> {
    if has_path_traversal_or_nul(backup_path) {
        return Err(BackupError::Io(io::Error::new(
            ErrorKind::InvalidInput,
            "path traversal or invalid backup path rejected",
        )));
    }
    let src = open_isolated_regular_file_read_only(existing_path).map_err(BackupError::Io)?;
    let existing_bytes = read_bounded(src, MAX_SIDECAR_XMP_BYTES).map_err(BackupError::Io)?;

    let mut bak_file = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(backup_path)
    {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(BackupError::BackupAlreadyExists);
        }
        Err(err) => return Err(BackupError::Io(err)),
    };

    let write_res = (|| -> std::io::Result<()> {
        bak_file.write_all(&existing_bytes)?;
        bak_file.flush()?;
        bak_file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        drop(bak_file);
        let _ = fs::remove_file(backup_path);
        return Err(BackupError::Io(err));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn synthetic_jpeg(payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        // SOI
        out.extend_from_slice(&[0xFF, 0xD8]);
        // APP0 segment (length = 6: 2 length bytes + 4 identifier bytes)
        out.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x06, b'J', b'F', b'I', b'F']);
        // SOS segment (length = 2: header only)
        out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02]);
        // Synthetic entropy-coded bytes
        out.extend_from_slice(payload);
        // EOI
        out.extend_from_slice(&[0xFF, 0xD9]);
        out
    }

    fn synthetic_xpacket() -> &'static [u8] {
        br#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF/></x:xmpmeta><?xpacket end="w"?>"#
    }

    fn synthetic_xmpmeta_only() -> &'static [u8] {
        br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF><rdf:Description/></rdf:RDF></x:xmpmeta>"#
    }

    fn temp_file_path(label: &str) -> PathBuf {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "zorya_photo_raw_meta_{}_{}_{}.dng",
            label,
            std::process::id(),
            seq
        ))
    }

    #[test]
    fn extracts_both_jpeg_preview_and_xmp_from_synthetic_raw() {
        let jpeg = synthetic_jpeg(b"\x10\x20\xFF\x00\x30\x40");
        let xmp = synthetic_xpacket();

        let mut raw = vec![0x49, 0x49, 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00];
        let expected_offset = raw.len();
        raw.extend_from_slice(&jpeg);
        raw.extend_from_slice(b"\x00\x01\x02\x03");
        raw.extend_from_slice(xmp);
        raw.extend_from_slice(b"\xDE\xAD\xBE\xEF");

        let original = raw.clone();
        let meta = extract_raw_metadata_from_bytes(&raw);

        let preview = meta.jpeg_preview.expect("expected embedded JPEG preview");
        assert_eq!(preview.offset, expected_offset);
        assert_eq!(preview.bytes, jpeg);
        assert_eq!(preview.byte_len(), jpeg.len());
        assert_eq!(
            preview.summary(),
            EmbeddedJpegPreviewInfo {
                offset: expected_offset,
                byte_len: jpeg.len(),
            }
        );

        let extracted_xmp = meta.xmp.expect("expected embedded XMP packet");
        assert_eq!(extracted_xmp.as_bytes(), xmp);
        assert_eq!(raw, original);
    }

    #[test]
    fn selects_largest_valid_embedded_jpeg_preview() {
        let small = synthetic_jpeg(b"tiny");
        let large = synthetic_jpeg(b"much_larger_synthetic_preview_payload_0123456789");

        let mut raw = vec![0xAA; 12];
        raw.extend_from_slice(&small);
        raw.extend_from_slice(&[0x00; 8]);
        let large_offset = raw.len();
        raw.extend_from_slice(&large);

        let preview = extract_embedded_jpeg_preview(&raw).expect("expected largest JPEG preview");
        assert_eq!(preview.offset, large_offset);
        assert_eq!(preview.bytes, large);
    }

    #[test]
    fn extracts_jpeg_preview_only_when_xmp_absent() {
        let jpeg = synthetic_jpeg(b"preview-only");
        let mut raw = vec![0x01, 0x02, 0x03];
        raw.extend_from_slice(&jpeg);

        let meta = extract_raw_metadata_from_bytes(&raw);
        assert_eq!(meta.jpeg_preview.expect("expected preview").bytes, jpeg);
        assert_eq!(meta.xmp, None);
    }

    #[test]
    fn extracts_xmp_only_when_preview_absent() {
        let xmp = synthetic_xmpmeta_only();
        let mut raw = vec![0x00; 16];
        raw.extend_from_slice(xmp);
        raw.extend_from_slice(&[0xFF; 4]);

        let meta = extract_raw_metadata_from_bytes(&raw);
        assert_eq!(meta.jpeg_preview, None);
        assert_eq!(meta.xmp.expect("expected fallback xmpmeta").as_bytes(), xmp);
    }

    #[test]
    fn handles_empty_and_neither_present_gracefully() {
        assert_eq!(extract_raw_metadata_from_bytes(&[]), RawMetadata::default());
        assert_eq!(
            extract_raw_metadata_from_bytes(b"plain synthetic raw bytes with no markers"),
            RawMetadata::default()
        );
    }

    #[test]
    fn handles_truncated_jpeg_and_false_soi_without_panicking() {
        // False SOI followed by non-marker bytes.
        assert_eq!(extract_embedded_jpeg_preview(b"\xFF\xD8abc\xFF\xD9"), None);
        // Valid SOI + APP0, truncated segment length.
        assert_eq!(
            extract_embedded_jpeg_preview(b"\xFF\xD8\xFF\xE0\x00\x20"),
            None
        );
        // Valid SOI + APP0 + SOS, missing EOI.
        assert_eq!(
            extract_embedded_jpeg_preview(b"\xFF\xD8\xFF\xE0\x00\x02\xFF\xDA\x00\x02data"),
            None
        );
        // Truncated right at marker prefix.
        assert_eq!(extract_embedded_jpeg_preview(b"\xFF\xD8\xFF"), None);
    }

    #[test]
    fn handles_truncated_and_invalid_utf8_xmp_without_panicking() {
        // Missing <?xpacket end.
        assert_eq!(
            extract_embedded_xmp(br#"<?xpacket begin=""?><x:xmpmeta></x:xmpmeta>"#),
            None
        );
        // Missing closing ?> after <?xpacket end.
        assert_eq!(
            extract_embedded_xmp(br#"<?xpacket begin=""?><?xpacket end="w""#),
            None
        );
        // Truncated <x:xmpmeta.
        assert_eq!(
            extract_embedded_xmp(br#"<x:xmpmeta xmlns:x="adobe:ns:meta/">"#),
            None
        );
        // Invalid UTF-8 inside xpacket.
        let mut bad_utf8 = br#"<?xpacket begin=""?>"#.to_vec();
        bad_utf8.extend_from_slice(&[0xFF, 0xFE, 0xFD]);
        bad_utf8.extend_from_slice(br#"<?xpacket end="w"?>"#);
        assert_eq!(extract_embedded_xmp(&bad_utf8), None);
    }

    #[test]
    fn file_extraction_is_strictly_read_only() {
        let path = temp_file_path("readonly");
        let jpeg = synthetic_jpeg(b"readonly-preview");
        let xmp = synthetic_xpacket();
        let mut bytes = vec![0x4D, 0x4D, 0x00, 0x2A];
        bytes.extend_from_slice(&jpeg);
        bytes.extend_from_slice(xmp);

        fs::write(&path, &bytes).expect("write synthetic temp file");

        let meta = extract_raw_metadata_from_file(&path).expect("read-only extraction succeeds");
        assert_eq!(meta.jpeg_preview.expect("preview present").bytes, jpeg);
        assert_eq!(meta.xmp.expect("xmp present").as_bytes(), xmp);

        let after = fs::read(&path).expect("re-read synthetic temp file");
        assert_eq!(after, bytes, "original file bytes must remain unmodified");

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn detects_raw_extensions_case_insensitively() {
        assert!(is_raw_extension("CR3"));
        assert!(is_raw_extension(".dng"));
        assert!(is_raw_extension("NEF"));
        assert!(!is_raw_extension("jpg"));
        assert!(!is_raw_extension("png"));
    }

    #[test]
    fn parses_xmp_summary_from_attributes_and_rdf_elements() {
        let xmp = r#"<?xpacket begin="" id="synthetic"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description xmp:Rating="4" xmp:Label="Green">
      <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Sunset &amp; Ridge</rdf:li></rdf:Alt></dc:title>
      <dc:subject><rdf:Bag><rdf:li>landscape</rdf:li><rdf:li>mountain</rdf:li></rdf:Bag></dc:subject>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

        let summary = parse_xmp_summary(xmp).expect("expected parsed XmpSummary");
        assert_eq!(summary.rating, Some(4));
        assert_eq!(summary.label.as_deref(), Some("Green"));
        assert_eq!(summary.title.as_deref(), Some("Sunset & Ridge"));
        assert_eq!(summary.subjects, vec!["landscape", "mountain"]);
    }

    #[test]
    fn parses_xmp_summary_from_element_tags_and_single_quotes() {
        let xmp = r#"<x:xmpmeta><rdf:Description xmp:Label='Select'>
            <xmp:Rating>-1</xmp:Rating>
            <dc:title>Studio Frame</dc:title>
        </rdf:Description></x:xmpmeta>"#;

        let summary = parse_xmp_summary(xmp).expect("expected parsed XmpSummary");
        assert_eq!(summary.rating, Some(-1));
        assert_eq!(summary.label.as_deref(), Some("Select"));
        assert_eq!(summary.title.as_deref(), Some("Studio Frame"));
        assert!(summary.subjects.is_empty());
    }

    #[test]
    fn handles_malformed_or_empty_xmp_summary_gracefully() {
        assert_eq!(parse_xmp_summary(""), None);
        assert_eq!(
            parse_xmp_summary(r#"<x:xmpmeta><rdf:RDF/></x:xmpmeta>"#),
            None
        );
        // Non-numeric rating and empty label, plus unclosed quote / unclosed rdf:li.
        assert_eq!(
            parse_xmp_summary(
                r#"<rdf:Description xmp:Rating="abc" xmp:Label=""><dc:title><rdf:Alt><rdf:li>unclosed</dc:title></rdf:Description>"#
            ),
            None
        );
    }

    #[test]
    fn loads_matching_sidecar_xmp_case_insensitively_and_read_only() {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zorya_photo_sidecar_unit_{}_{}",
            std::process::id(),
            seq
        ));
        fs::create_dir_all(&dir).expect("create temp dir");

        let raw_path = dir.join("IMG_1234.CR3");
        let sidecar_path = dir.join("img_1234.XMP");
        let raw_bytes = b"synthetic-cr3-bytes";
        let sidecar_bytes =
            br#"<x:xmpmeta><rdf:Description xmp:Rating="5" xmp:Label="Purple"/></x:xmpmeta>"#;

        fs::write(&raw_path, raw_bytes).expect("write synthetic raw");
        fs::write(&sidecar_path, sidecar_bytes).expect("write synthetic sidecar");

        let sidecar = extract_sidecar_xmp_for_raw(&raw_path);
        assert_eq!(sidecar.path.as_deref(), Some(sidecar_path.as_path()));
        assert_eq!(
            sidecar.xmp.as_deref(),
            Some(std::str::from_utf8(sidecar_bytes).expect("valid utf8"))
        );
        let summary = sidecar.summary.expect("expected parsed sidecar summary");
        assert_eq!(summary.rating, Some(5));
        assert_eq!(summary.label.as_deref(), Some("Purple"));

        assert_eq!(fs::read(&raw_path).expect("re-read raw"), raw_bytes);
        assert_eq!(
            fs::read(&sidecar_path).expect("re-read sidecar"),
            sidecar_bytes
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn handles_missing_empty_and_invalid_utf8_sidecar_gracefully() {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zorya_photo_sidecar_bad_{}_{}",
            std::process::id(),
            seq
        ));
        fs::create_dir_all(&dir).expect("create temp dir");

        let missing_raw = dir.join("missing.dng");
        fs::write(&missing_raw, b"raw").expect("write raw");
        assert_eq!(
            extract_sidecar_xmp_for_raw(&missing_raw),
            SidecarXmpMetadata::default()
        );

        let empty_raw = dir.join("empty.dng");
        fs::write(&empty_raw, b"raw").expect("write raw");
        fs::write(dir.join("empty.xmp"), b"   \n  ").expect("write empty xmp");
        assert_eq!(
            extract_sidecar_xmp_for_raw(&empty_raw),
            SidecarXmpMetadata::default()
        );

        let bad_utf8_raw = dir.join("bad_utf8.dng");
        fs::write(&bad_utf8_raw, b"raw").expect("write raw");
        fs::write(dir.join("bad_utf8.xmp"), [0xFF_u8, 0xFE, 0xFD]).expect("write invalid utf8");
        assert_eq!(
            extract_sidecar_xmp_for_raw(&bad_utf8_raw),
            SidecarXmpMetadata::default()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn builds_safe_deterministic_preview_export_paths() {
        assert_eq!(
            preview_export_filename(Path::new("/photos/IMG_0001.CR3")).as_deref(),
            Some("IMG_0001_preview.jpg")
        );
        assert_eq!(
            preview_export_filename(Path::new("nested/shot.dng")).as_deref(),
            Some("shot_preview.jpg")
        );
        assert_eq!(preview_export_filename(Path::new("..")), None);
        assert_eq!(
            plan_preview_export_path(Path::new("/src/IMG_0001.CR3"), Path::new("/out/previews")),
            Some(PathBuf::from("/out/previews/IMG_0001_preview.jpg"))
        );
    }

    #[test]
    fn fnv1a_64_is_deterministic_and_sensitive_to_content() {
        let jpeg_a = synthetic_jpeg(b"identical_preview");
        let jpeg_b = synthetic_jpeg(b"different_preview");
        assert_eq!(fnv1a_64(&jpeg_a), fnv1a_64(&jpeg_a));
        assert_ne!(fnv1a_64(&jpeg_a), fnv1a_64(&jpeg_b));

        let meta_a = extract_raw_metadata_from_bytes(&jpeg_a);
        assert_eq!(meta_a.preview_hash, Some(fnv1a_64(&jpeg_a)));
        assert_eq!(
            extract_raw_metadata_from_bytes(b"no-preview").preview_hash,
            None
        );
    }

    #[test]
    fn build_xmp_packet_escapes_special_chars_and_round_trips() {
        let summary = XmpSummary {
            rating: Some(5),
            label: Some(String::from(r#"Green & "Top" <Pick>"#)),
            title: Some(String::from("Ridge & Valley's <Dawn>")),
            subjects: vec![String::from("rock & sky"), String::from("alpine's")],
        };

        let packet = build_xmp_packet(&summary);
        assert!(packet.contains("&amp;"));
        assert!(packet.contains("&lt;"));
        assert!(packet.contains("&gt;"));
        assert!(packet.contains("&quot;"));
        assert!(packet.contains("&apos;"));

        let parsed = parse_xmp_summary(&packet).expect("generated XMP should parse back");
        assert_eq!(parsed, summary);
    }

    #[test]
    fn atomic_sidecar_write_preserves_raw_respects_overwrite_and_cleans_temp_on_failure() {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zorya_photo_atomic_xmp_{}_{}",
            std::process::id(),
            seq
        ));
        fs::create_dir_all(&dir).expect("create temp dir");

        let raw_path = dir.join("shot_001.CR3");
        let raw_bytes = b"synthetic-cr3-must-never-change".to_vec();
        fs::write(&raw_path, &raw_bytes).expect("write synthetic raw");

        let first_xmp = build_xmp_packet(&XmpSummary {
            rating: Some(4),
            label: Some(String::from("Blue")),
            ..XmpSummary::default()
        });

        // 1. Successful atomic write.
        let sidecar_path =
            write_sidecar_xmp_for_raw_atomic(&raw_path, &first_xmp, false).expect("write sidecar");
        assert_eq!(sidecar_path, dir.join("shot_001.xmp"));
        assert_eq!(
            fs::read_to_string(&sidecar_path).expect("read sidecar"),
            first_xmp
        );
        assert_eq!(
            fs::read(&raw_path).expect("re-read raw"),
            raw_bytes,
            "RAW file must remain byte-for-byte unchanged"
        );

        // 2. Refuses overwrite when overwrite == false and preserves existing content.
        let second_xmp = build_xmp_packet(&XmpSummary {
            rating: Some(5),
            label: Some(String::from("Green")),
            ..XmpSummary::default()
        });
        let refuse = write_sidecar_xmp_atomic(&sidecar_path, &second_xmp, false)
            .expect_err("must refuse overwrite when overwrite=false");
        assert!(matches!(refuse, XmpWriteError::TargetAlreadyExists(p) if p == sidecar_path));
        assert_eq!(
            fs::read_to_string(&sidecar_path).expect("re-read existing sidecar"),
            first_xmp
        );

        // 3. Replaces atomically when overwrite == true.
        write_sidecar_xmp_atomic(&sidecar_path, &second_xmp, true)
            .expect("overwrite=true should replace sidecar");
        assert_eq!(
            fs::read_to_string(&sidecar_path).expect("read overwritten sidecar"),
            second_xmp
        );

        // 4. Rejects non-.xmp target path.
        let invalid = write_sidecar_xmp_atomic(&raw_path, &second_xmp, true)
            .expect_err("must reject non-xmp path");
        assert!(matches!(invalid, XmpWriteError::InvalidTargetPath(p) if p == raw_path));

        // 5. Induced rename failure (target path is a directory) cleans up temporary file.
        let dir_target = dir.join("blocked.xmp");
        fs::create_dir_all(&dir_target).expect("create blocking directory");
        let rename_err = write_sidecar_xmp_atomic(&dir_target, &second_xmp, true)
            .expect_err("renaming over directory must fail");
        assert!(matches!(rename_err, XmpWriteError::Io { .. }));

        // Verify no stray .tmp. files remain in dir.
        let leftover_temps: Vec<_> = fs::read_dir(&dir)
            .expect("read dir")
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(
            leftover_temps.is_empty(),
            "no temp files should remain after write or failure"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_valid_mwg_face_regions_and_skips_malformed_or_non_face() {
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description>
      <mwg-rs:Regions rdf:parseType="Resource">
        <mwg-rs:RegionList>
          <rdf:Bag>
            <rdf:li rdf:parseType="Resource">
              <mwg-rs:Type>Face</mwg-rs:Type>
              <mwg-rs:Area stArea:x="0.50" stArea:y="0.40" stArea:w="0.20" stArea:h="0.30" stArea:unit="normalized"/>
            </rdf:li>
            <rdf:li mwg-rs:Type="Face" stArea:x="0.25" stArea:y="0.25" stArea:w="0.10" stArea:h="0.15"/>
            <rdf:li mwg-rs:Type="Pet" stArea:x="0.80" stArea:y="0.80" stArea:w="0.10" stArea:h="0.10"/>
            <rdf:li mwg-rs:Type="Face" stArea:x="1.50" stArea:y="0.50" stArea:w="0.10" stArea:h="0.10"/>
            <rdf:li mwg-rs:Type="Face" stArea:x="0.50" stArea:y="0.50" stArea:w="0.00" stArea:h="0.10"/>
            <rdf:li mwg-rs:Type="Face" stArea:x="100" stArea:y="100" stArea:w="50" stArea:h="50" stArea:unit="pixel"/>
          </rdf:Bag>
        </mwg-rs:RegionList>
      </mwg-rs:Regions>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>"#;

        let regions = parse_mwg_face_regions(xmp);
        assert_eq!(
            regions,
            vec![
                FaceRegion {
                    x: 0.50,
                    y: 0.40,
                    w: 0.20,
                    h: 0.30,
                },
                FaceRegion {
                    x: 0.25,
                    y: 0.25,
                    w: 0.10,
                    h: 0.15,
                },
            ]
        );
        assert!(parse_mwg_face_regions("").is_empty());
        assert!(parse_mwg_face_regions("<x:xmpmeta><rdf:RDF/></x:xmpmeta>").is_empty());
    }

    fn push_u16(buf: &mut Vec<u8>, v: u16, little_endian: bool) {
        if little_endian {
            buf.extend_from_slice(&v.to_le_bytes());
        } else {
            buf.extend_from_slice(&v.to_be_bytes());
        }
    }

    fn push_u32(buf: &mut Vec<u8>, v: u32, little_endian: bool) {
        if little_endian {
            buf.extend_from_slice(&v.to_le_bytes());
        } else {
            buf.extend_from_slice(&v.to_be_bytes());
        }
    }

    fn build_synthetic_exif_jpeg(
        little_endian: bool,
        use_exif_subifd: bool,
        datetime: &str,
    ) -> Vec<u8> {
        let mut dt_bytes = datetime.as_bytes().to_vec();
        dt_bytes.push(0);

        let mut tiff = Vec::new();
        tiff.extend_from_slice(if little_endian { b"II" } else { b"MM" });
        push_u16(&mut tiff, 42, little_endian);
        push_u32(&mut tiff, 8, little_endian);

        if use_exif_subifd {
            // IFD0 at offset 8: 1 entry (ExifIFD pointer 0x8769)
            push_u16(&mut tiff, 1, little_endian);
            push_u16(&mut tiff, 0x8769, little_endian);
            push_u16(&mut tiff, 4, little_endian); // LONG
            push_u32(&mut tiff, 1, little_endian);
            push_u32(&mut tiff, 26, little_endian);
            push_u32(&mut tiff, 0, little_endian); // next IFD

            // ExifIFD at offset 26: 1 entry (DateTimeOriginal 0x9003)
            push_u16(&mut tiff, 1, little_endian);
            push_u16(&mut tiff, 0x9003, little_endian);
            push_u16(&mut tiff, 2, little_endian); // ASCII
            push_u32(&mut tiff, dt_bytes.len() as u32, little_endian);
            push_u32(&mut tiff, 44, little_endian);
            push_u32(&mut tiff, 0, little_endian); // next IFD
            tiff.extend_from_slice(&dt_bytes);
        } else {
            // IFD0 at offset 8: 1 entry (DateTime 0x0132 fallback)
            push_u16(&mut tiff, 1, little_endian);
            push_u16(&mut tiff, 0x0132, little_endian);
            push_u16(&mut tiff, 2, little_endian); // ASCII
            push_u32(&mut tiff, dt_bytes.len() as u32, little_endian);
            push_u32(&mut tiff, 26, little_endian);
            push_u32(&mut tiff, 0, little_endian); // next IFD
            tiff.extend_from_slice(&dt_bytes);
        }

        let app1_len = (2 + 6 + tiff.len()) as u16;
        let mut jpeg = Vec::new();
        jpeg.extend_from_slice(&[0xFF, 0xD8]);
        jpeg.extend_from_slice(&[0xFF, 0xE1]);
        jpeg.extend_from_slice(&app1_len.to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        jpeg
    }

    #[test]
    fn extracts_exif_datetime_original_endianness_and_handles_malformed() {
        let le_jpeg = build_synthetic_exif_jpeg(true, true, "2026:05:01 12:00:00");
        assert_eq!(
            extract_exif_datetime_original_from_jpeg(&le_jpeg).as_deref(),
            Some("2026:05:01 12:00:00")
        );

        let be_fallback_jpeg = build_synthetic_exif_jpeg(false, false, "2026:05:01 12:00:05");
        assert_eq!(
            extract_exif_datetime_original_from_jpeg(&be_fallback_jpeg).as_deref(),
            Some("2026:05:01 12:00:05")
        );

        // Missing EXIF segment -> None.
        assert_eq!(
            extract_exif_datetime_original_from_jpeg(&[0xFF, 0xD8, 0xFF, 0xD9]),
            None
        );

        // Truncated buffers and non-JPEG bytes -> None without panicking.
        for cut in 0..le_jpeg.len() {
            let _ = extract_exif_datetime_original_from_jpeg(&le_jpeg[..cut]);
        }
        assert_eq!(
            extract_exif_datetime_original_from_jpeg(b"not a jpeg"),
            None
        );
    }

    // PT-BR: Constrói JPEG sintético com DateTimeOriginal e SubSecTimeOriginal opcional.
    // EN-GB: Builds a synthetic JPEG with DateTimeOriginal and optional SubSecTimeOriginal.
    // AI-CTX: Test helper verifying millisecond EXIF timestamp extraction without real image files.
    fn build_synthetic_exif_subsec_jpeg(dt: &str, subsec: Option<&str>) -> Vec<u8> {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset

        // IFD0 with 1 entry: ExifIFD pointer (0x8769) -> offset 26
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x8769u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes()); // LONG
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&26u32.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD

        let mut dt_bytes = dt.as_bytes().to_vec();
        dt_bytes.push(0);

        let subsec_bytes = subsec.map(|s| {
            let mut b = s.as_bytes().to_vec();
            b.push(0);
            b
        });

        let exif_entry_count = if subsec_bytes.is_some() { 2u16 } else { 1u16 };
        let data_offset = 26u32 + 2 + u32::from(exif_entry_count) * 12 + 4;
        tiff.extend_from_slice(&exif_entry_count.to_le_bytes());

        // 0x9003 DateTimeOriginal
        tiff.extend_from_slice(&0x9003u16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&(dt_bytes.len() as u32).to_le_bytes());
        tiff.extend_from_slice(&data_offset.to_le_bytes());

        // 0x9291 SubSecTimeOriginal (optional)
        if let Some(ref sb) = subsec_bytes {
            tiff.extend_from_slice(&0x9291u16.to_le_bytes());
            tiff.extend_from_slice(&2u16.to_le_bytes());
            tiff.extend_from_slice(&(sb.len() as u32).to_le_bytes());
            if sb.len() <= 4 {
                let mut inline = [0u8; 4];
                inline[..sb.len()].copy_from_slice(sb);
                tiff.extend_from_slice(&inline);
            } else {
                let sb_off = data_offset + dt_bytes.len() as u32;
                tiff.extend_from_slice(&sb_off.to_le_bytes());
            }
        }
        tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD
        tiff.extend_from_slice(&dt_bytes);
        if let Some(ref sb) = subsec_bytes {
            if sb.len() > 4 {
                tiff.extend_from_slice(sb);
            }
        }

        let app1_len = (2 + 6 + tiff.len()) as u16;
        let mut jpeg = Vec::new();
        jpeg.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xE1]);
        jpeg.extend_from_slice(&app1_len.to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        jpeg
    }

    #[test]
    fn extracts_exif_subsec_time_original_normalized_to_millis() {
        let cases = [
            (Some("5"), "2026:05:01 12:00:00.500"),
            (Some("05"), "2026:05:01 12:00:00.050"),
            (Some("250"), "2026:05:01 12:00:00.250"),
            (Some("9876"), "2026:05:01 12:00:00.987"),
            (None, "2026:05:01 12:00:00"),
            (Some("abc"), "2026:05:01 12:00:00"),
        ];
        for (subsec, expected) in cases {
            let jpeg = build_synthetic_exif_subsec_jpeg("2026:05:01 12:00:00", subsec);
            assert_eq!(
                extract_exif_datetime_original_from_jpeg(&jpeg).as_deref(),
                Some(expected),
                "unexpected result for subsec={subsec:?}"
            );
        }
    }

    fn make_raw_test_candidate(
        path: PathBuf,
        ext: Option<&str>,
        byte_size: u64,
    ) -> crate::model::PhotoCandidate {
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        crate::model::PhotoCandidate {
            path,
            file_name,
            extension: ext.map(normalize_extension),
            byte_size,
            favorite: false,
            unreadable: false,
            embedded_preview: None,
            preview_hash: None,
            focus_score: None,
            exif_datetime_original: None,
            face_regions: None,
            face_focus_scores: None,
            embedded_xmp: None,
            xmp_summary: None,
            sidecar_xmp: None,
            sidecar_xmp_summary: None,
        }
    }

    #[test]
    fn write_selection_sidecars_writes_keep_and_reject_skips_existing_and_preserves_raw() {
        use crate::model::{EvaluatedPhoto, RejectionReason};

        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zorya_photo_selection_xmp_{}_{}",
            std::process::id(),
            seq
        ));
        fs::create_dir_all(&dir).expect("create temp dir");

        let keep_raw = dir.join("keep_001.cr3");
        let keep_raw_bytes = b"synthetic-keep-raw-bytes".to_vec();
        fs::write(&keep_raw, &keep_raw_bytes).expect("write keep raw");

        let reject_raw = dir.join("reject_002.txt");
        let reject_raw_bytes = b"synthetic-reject-bytes".to_vec();
        fs::write(&reject_raw, &reject_raw_bytes).expect("write reject raw");

        let existing_raw = dir.join("existing_003.cr3");
        let existing_raw_bytes = b"synthetic-existing-raw".to_vec();
        fs::write(&existing_raw, &existing_raw_bytes).expect("write existing raw");
        let existing_xmp = dir.join("existing_003.XMP");
        let existing_xmp_bytes = b"pre-existing-sidecar-must-remain-untouched".to_vec();
        fs::write(&existing_xmp, &existing_xmp_bytes).expect("write existing sidecar");

        let missing_dir_raw = dir.join("does_not_exist_dir").join("err_004.cr3");

        let mut keep_cand = make_raw_test_candidate(keep_raw.clone(), Some("cr3"), 1024);
        keep_cand.xmp_summary = Some(XmpSummary {
            rating: Some(5),
            label: Some(String::from("Green & Pick")),
            ..XmpSummary::default()
        });

        let reject_cand = make_raw_test_candidate(reject_raw.clone(), Some("txt"), 0);
        let existing_cand = make_raw_test_candidate(existing_raw.clone(), Some("cr3"), 1024);
        let err_cand = make_raw_test_candidate(missing_dir_raw.clone(), Some("cr3"), 1024);

        let report = SelectionReport {
            total_scanned: 4,
            kept: 2,
            rejected: 2,
            rejection_reason_counts: Default::default(),
            duplicate_group_count: 0,
            duplicate_groups: Vec::new(),
            burst_group_count: 0,
            burst_groups: Vec::new(),
            favorites: None,
            selection_xmp_write: None,
            items: vec![
                EvaluatedPhoto {
                    candidate: keep_cand,
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: Vec::new(),
                },
                EvaluatedPhoto {
                    candidate: reject_cand,
                    decision: SelectionDecision::Reject(vec![
                        RejectionReason::UnsupportedExtension,
                        RejectionReason::EmptyFile,
                    ]),
                    overridden_rejection_reasons: Vec::new(),
                },
                EvaluatedPhoto {
                    candidate: existing_cand,
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: Vec::new(),
                },
                EvaluatedPhoto {
                    candidate: err_cand,
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: Vec::new(),
                },
            ],
        };

        let summary = write_selection_sidecars(&report, false);
        assert_eq!(summary.written, 2);
        assert_eq!(summary.overwritten, 0);
        assert_eq!(summary.skipped_existing, 1);
        assert_eq!(summary.skipped_backup_exists, 0);
        assert_eq!(summary.errors, 1);
        assert_eq!(summary.error_details.len(), 1);
        assert_eq!(summary.error_details[0].path, missing_dir_raw);

        // Verify Keep sidecar content.
        let keep_xmp = fs::read_to_string(dir.join("keep_001.xmp")).expect("read keep xmp");
        assert!(keep_xmp.contains(r#"xmlns:zorya="http://ns.zorya-suite.org/photo/1.0/""#));
        assert!(keep_xmp.contains(r#"zorya:decision="Keep""#));
        assert!(keep_xmp.contains(r#"xmp:Rating="5""#));
        assert!(keep_xmp.contains(r#"xmp:Label="Green &amp; Pick""#));
        assert!(!keep_xmp.contains("zorya:rejectionReasons"));

        // Verify Reject sidecar content (no Rating/Label when absent).
        let reject_xmp = fs::read_to_string(dir.join("reject_002.xmp")).expect("read reject xmp");
        assert!(reject_xmp.contains(r#"zorya:decision="Reject""#));
        assert!(!reject_xmp.contains("xmp:Rating="));
        assert!(!reject_xmp.contains("xmp:Label="));
        assert!(reject_xmp.contains(
            "<zorya:rejectionReasons><rdf:Seq><rdf:li>UnsupportedExtension</rdf:li><rdf:li>EmptyFile</rdf:li></rdf:Seq></zorya:rejectionReasons>"
        ));

        // Verify original RAW files and pre-existing sidecar are byte-for-byte unchanged.
        assert_eq!(fs::read(&keep_raw).expect("read keep raw"), keep_raw_bytes);
        assert_eq!(
            fs::read(&reject_raw).expect("read reject raw"),
            reject_raw_bytes
        );
        assert_eq!(
            fs::read(&existing_raw).expect("read existing raw"),
            existing_raw_bytes
        );
        assert_eq!(
            fs::read(&existing_xmp).expect("read existing xmp"),
            existing_xmp_bytes
        );
        assert!(!dir.join("existing_003.xmp").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_selection_sidecars_overwrite_creates_backup_skips_existing_bak_and_writes_rating_label(
    ) {
        use crate::model::{EvaluatedPhoto, RejectionReason};

        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zorya_photo_overwrite_bak_{}_{}",
            std::process::id(),
            seq
        ));
        fs::create_dir_all(&dir).expect("create temp dir");

        // 1. Candidate with existing sidecar and NO backup yet -> should back up to .xmp.bak and overwrite.
        let ov_raw = dir.join("ov_001.cr3");
        let ov_raw_bytes = b"synthetic-ov-raw-bytes".to_vec();
        fs::write(&ov_raw, &ov_raw_bytes).expect("write ov raw");
        let ov_xmp = dir.join("ov_001.xmp");
        let old_ov_xmp_bytes = b"old-sidecar-bytes-must-become-bak".to_vec();
        fs::write(&ov_xmp, &old_ov_xmp_bytes).expect("write old ov xmp");

        let mut ov_cand = make_raw_test_candidate(ov_raw.clone(), Some("cr3"), 1024);
        ov_cand.sidecar_xmp_summary = Some(XmpSummary {
            rating: Some(4),
            label: Some(String::from("Blue")),
            ..XmpSummary::default()
        });

        // 2. Candidate with existing sidecar AND pre-existing .xmp.bak -> must skip entirely.
        let bak_raw = dir.join("bak_002.cr3");
        let bak_raw_bytes = b"synthetic-bak-raw-bytes".to_vec();
        fs::write(&bak_raw, &bak_raw_bytes).expect("write bak raw");
        let bak_xmp = dir.join("bak_002.xmp");
        let bak_xmp_bytes = b"current-sidecar-must-remain-untouched".to_vec();
        fs::write(&bak_xmp, &bak_xmp_bytes).expect("write bak xmp");
        let bak_file = dir.join("bak_002.xmp.bak");
        let bak_file_bytes = b"preexisting-backup-must-not-be-clobbered".to_vec();
        fs::write(&bak_file, &bak_file_bytes).expect("write bak file");
        let bak_cand = make_raw_test_candidate(bak_raw.clone(), Some("cr3"), 1024);

        // 3. Brand-new candidate with no sidecar -> written as new (no .bak), rating only (no label).
        let new_raw = dir.join("new_003.dng");
        let new_raw_bytes = b"synthetic-new-raw-bytes".to_vec();
        fs::write(&new_raw, &new_raw_bytes).expect("write new raw");
        let mut new_cand = make_raw_test_candidate(new_raw.clone(), Some("dng"), 1024);
        new_cand.xmp_summary = Some(XmpSummary {
            rating: Some(1),
            label: None,
            ..XmpSummary::default()
        });

        let report = SelectionReport {
            total_scanned: 3,
            kept: 2,
            rejected: 1,
            rejection_reason_counts: Default::default(),
            duplicate_group_count: 0,
            duplicate_groups: Vec::new(),
            burst_group_count: 0,
            burst_groups: Vec::new(),
            favorites: None,
            selection_xmp_write: None,
            items: vec![
                EvaluatedPhoto {
                    candidate: ov_cand,
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: Vec::new(),
                },
                EvaluatedPhoto {
                    candidate: bak_cand,
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: Vec::new(),
                },
                EvaluatedPhoto {
                    candidate: new_cand,
                    decision: SelectionDecision::Reject(vec![RejectionReason::XmpFilterMismatch]),
                    overridden_rejection_reasons: Vec::new(),
                },
            ],
        };

        let summary = write_selection_sidecars(&report, true);
        assert_eq!(summary.written, 1);
        assert_eq!(summary.overwritten, 1);
        assert_eq!(summary.skipped_existing, 0);
        assert_eq!(summary.skipped_backup_exists, 1);
        assert_eq!(summary.errors, 0);

        // Verify .xmp.bak is byte-identical to old sidecar and new sidecar has decision + Rating/Label.
        assert_eq!(
            fs::read(dir.join("ov_001.xmp.bak")).expect("read ov bak"),
            old_ov_xmp_bytes
        );
        let new_ov_xmp = fs::read_to_string(&ov_xmp).expect("read overwritten ov xmp");
        assert!(new_ov_xmp.contains(r#"zorya:decision="Keep""#));
        assert!(new_ov_xmp.contains(r#"xmp:Rating="4""#));
        assert!(new_ov_xmp.contains(r#"xmp:Label="Blue""#));

        // Verify pre-existing .bak caused skip: both sidecar and .bak untouched.
        assert_eq!(fs::read(&bak_xmp).expect("read bak xmp"), bak_xmp_bytes);
        assert_eq!(fs::read(&bak_file).expect("read bak file"), bak_file_bytes);

        // Verify new candidate written without .bak, Rating present, Label absent.
        assert!(!dir.join("new_003.xmp.bak").exists());
        let new_xmp = fs::read_to_string(dir.join("new_003.xmp")).expect("read new xmp");
        assert!(new_xmp.contains(r#"zorya:decision="Reject""#));
        assert!(new_xmp.contains(r#"xmp:Rating="1""#));
        assert!(!new_xmp.contains("xmp:Label="));
        assert!(new_xmp.contains("<rdf:li>XmpFilterMismatch</rdf:li>"));

        // Verify all RAW files remain byte-for-byte unchanged.
        assert_eq!(fs::read(&ov_raw).expect("read ov raw"), ov_raw_bytes);
        assert_eq!(fs::read(&bak_raw).expect("read bak raw"), bak_raw_bytes);
        assert_eq!(fs::read(&new_raw).expect("read new raw"), new_raw_bytes);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn blocks_path_traversal_and_nul_across_raw_meta_apis() {
        let traversal_paths = [
            Path::new(""),
            Path::new(".."),
            Path::new("../secret.dng"),
            Path::new("sub/../secret.dng"),
            Path::new("..\\secret.dng"),
            Path::new("dir\\.."),
            Path::new("shot\0.dng"),
        ];

        for bad in traversal_paths {
            assert!(
                extract_raw_metadata_from_file(bad).is_err(),
                "extract_raw_metadata_from_file must reject {bad:?}"
            );
            assert!(
                find_sidecar_xmp_path(bad).is_none(),
                "find_sidecar_xmp_path must reject {bad:?}"
            );
            assert_eq!(
                extract_sidecar_xmp_for_raw(bad),
                SidecarXmpMetadata::default(),
                "extract_sidecar_xmp_for_raw must return empty for {bad:?}"
            );
            assert_eq!(
                preview_export_filename(bad),
                None,
                "preview_export_filename must reject {bad:?}"
            );
            assert_eq!(
                plan_preview_export_path(bad, Path::new("/tmp/out")),
                None,
                "plan_preview_export_path must reject source {bad:?}"
            );
            assert_eq!(
                plan_preview_export_path(Path::new("/tmp/shot.CR3"), bad),
                None,
                "plan_preview_export_path must reject output_dir {bad:?}"
            );
            assert!(
                matches!(
                    write_sidecar_xmp_for_raw_atomic(bad, "<x:xmpmeta/>", false),
                    Err(XmpWriteError::InvalidTargetPath(_))
                ),
                "write_sidecar_xmp_for_raw_atomic must reject {bad:?}"
            );
        }

        let bad_xmp = Path::new("sub/../secret.xmp");
        assert!(matches!(
            write_sidecar_xmp_atomic(bad_xmp, "<x:xmpmeta/>", true),
            Err(XmpWriteError::InvalidTargetPath(_))
        ));
    }

    #[test]
    fn extract_raw_metadata_from_file_in_root_enforces_confinement() {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "zorya_photo_root_confine_{}_{}",
            std::process::id(),
            seq
        ));
        let root = base.join("root");
        let outside = base.join("outside");
        fs::create_dir_all(root.join("nested")).expect("create root/nested");
        fs::create_dir_all(&outside).expect("create outside");

        let jpeg = synthetic_jpeg(b"confined-preview");
        let inside_rel = Path::new("nested/shot.dng");
        let inside_abs = root.join(inside_rel);
        fs::write(&inside_abs, &jpeg).expect("write inside raw");

        let outside_abs = outside.join("secret.dng");
        fs::write(&outside_abs, synthetic_jpeg(b"outside-secret")).expect("write outside raw");

        // Relative and absolute paths inside root succeed.
        let meta_rel =
            extract_raw_metadata_from_file_in_root(&root, inside_rel).expect("relative inside ok");
        assert_eq!(meta_rel.jpeg_preview.expect("preview").bytes, jpeg);

        let meta_abs =
            extract_raw_metadata_from_file_in_root(&root, &inside_abs).expect("absolute inside ok");
        assert_eq!(meta_abs.jpeg_preview.expect("preview").bytes, jpeg);

        // Traversal and absolute escape fail.
        let err_rel =
            extract_raw_metadata_from_file_in_root(&root, Path::new("../outside/secret.dng"))
                .expect_err("traversal must fail");
        assert_eq!(err_rel.kind(), ErrorKind::InvalidInput);

        let err_abs = extract_raw_metadata_from_file_in_root(&root, &outside_abs)
            .expect_err("absolute outside path must fail");
        assert_eq!(err_abs.kind(), ErrorKind::PermissionDenied);

        // Directory target fails.
        assert!(extract_raw_metadata_from_file_in_root(&root, Path::new("nested")).is_err());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn read_bounded_rejects_oversized_files() {
        let path = temp_file_path("bounded_limit");
        fs::write(&path, vec![b'A'; 64]).expect("write synthetic bytes");

        let ok_file = File::open(&path).expect("open");
        assert_eq!(read_bounded(ok_file, 64).expect("exact limit ok").len(), 64);

        let too_big_file = File::open(&path).expect("open");
        let err = read_bounded(too_big_file, 63).expect_err("exceeding limit must fail");
        assert_eq!(err.kind(), ErrorKind::InvalidData);

        let _ = fs::remove_file(&path);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_for_raw_read_sidecar_and_atomic_write() {
        use std::os::unix::fs::symlink;

        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "zorya_photo_symlink_block_{}_{}",
            std::process::id(),
            seq
        ));
        let root = base.join("root");
        let outside = base.join("outside");
        fs::create_dir_all(&root).expect("create root");
        fs::create_dir_all(&outside).expect("create outside");

        let outside_raw = outside.join("secret.dng");
        fs::write(&outside_raw, synthetic_jpeg(b"secret-raw-preview")).expect("write outside raw");
        let outside_xmp = outside.join("secret.xmp");
        let outside_xmp_bytes =
            br#"<x:xmpmeta><rdf:Description xmp:Rating="5" xmp:Label="Secret"/></x:xmpmeta>"#;
        fs::write(&outside_xmp, outside_xmp_bytes).expect("write outside xmp");

        // Symlinked RAW file rejected by both direct and root-confined reads.
        let raw_link = root.join("linked.dng");
        symlink(&outside_raw, &raw_link).expect("create raw symlink");
        assert!(extract_raw_metadata_from_file(&raw_link).is_err());
        assert!(extract_raw_metadata_from_file_in_root(&root, &raw_link).is_err());

        // Symlinked exact .xmp sidecar rejected.
        let real_raw = root.join("exact_shot.CR3");
        fs::write(&real_raw, b"synthetic-raw").expect("write real raw");
        let exact_xmp_link = root.join("exact_shot.xmp");
        symlink(&outside_xmp, &exact_xmp_link).expect("create exact xmp symlink");
        assert_eq!(find_sidecar_xmp_path(&real_raw), None);
        assert_eq!(
            extract_sidecar_xmp_for_raw(&real_raw),
            SidecarXmpMetadata::default()
        );

        // Symlinked case-insensitive fallback .XMP sidecar rejected.
        let ci_raw = root.join("case_shot.CR3");
        fs::write(&ci_raw, b"synthetic-raw").expect("write ci raw");
        let ci_xmp_link = root.join("CASE_SHOT.XMP");
        symlink(&outside_xmp, &ci_xmp_link).expect("create ci xmp symlink");
        assert_eq!(find_sidecar_xmp_path(&ci_raw), None);
        assert_eq!(
            extract_sidecar_xmp_for_raw(&ci_raw),
            SidecarXmpMetadata::default()
        );

        // Atomic write refuses symlink target and leaves outside target unchanged.
        assert!(matches!(
            write_sidecar_xmp_atomic(&exact_xmp_link, "<x:xmpmeta/>", false),
            Err(XmpWriteError::InvalidTargetPath(_))
        ));
        assert!(matches!(
            write_sidecar_xmp_atomic(&exact_xmp_link, "<x:xmpmeta/>", true),
            Err(XmpWriteError::InvalidTargetPath(_))
        ));
        assert_eq!(
            fs::read(&outside_xmp).expect("re-read outside xmp"),
            outside_xmp_bytes
        );

        let _ = fs::remove_dir_all(&base);
    }
}
