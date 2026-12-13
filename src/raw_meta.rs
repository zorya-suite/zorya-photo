use crate::model::{normalize_extension, EmbeddedJpegPreviewInfo, XmpSummary};
use std::fs::File;
use std::io::Read;
use std::path::Path;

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

impl EmbeddedJpegPreview {
    /// Returns the length in bytes of the extracted JPEG preview.
    #[must_use]
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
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

/// Read-only metadata extracted from a RAW file without decoding sensor data.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RawMetadata {
    pub jpeg_preview: Option<EmbeddedJpegPreview>,
    pub xmp: Option<String>,
    pub xmp_summary: Option<XmpSummary>,
}

/// Returns `true` if `ext` matches a known RAW file extension (case-insensitive).
#[must_use]
pub fn is_raw_extension(ext: &str) -> bool {
    let normalized = normalize_extension(ext);
    RAW_EXTENSIONS.contains(&normalized.as_str())
}

/// Extracts an embedded JPEG preview and embedded XMP packet from a file opened strictly read-only.
///
/// No RAW sensor decoding or file mutation is performed.
pub fn extract_raw_metadata_from_file(path: &Path) -> std::io::Result<RawMetadata> {
    let mut file = File::open(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(extract_raw_metadata_from_bytes(&bytes))
}

/// Extracts an embedded JPEG preview and embedded XMP packet from an in-memory byte slice.
#[must_use]
pub fn extract_raw_metadata_from_bytes(bytes: &[u8]) -> RawMetadata {
    let xmp = extract_embedded_xmp(bytes);
    let xmp_summary = xmp.as_deref().and_then(parse_xmp_summary);
    RawMetadata {
        jpeg_preview: extract_embedded_jpeg_preview(bytes),
        xmp,
        xmp_summary,
    }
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
                    let Some(rel_ff) = bytes[i..].iter().position(|&b| b == 0xFF) else {
                        return None;
                    };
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
}
