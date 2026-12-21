use crate::model::FaceRegion;
use serde::Serialize;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

/// Sharpness/focus score computed over a decoded 8-bit grayscale pixel buffer.
///
/// Higher `score` values indicate stronger high-frequency edge/detail variance
/// (computed via 4-neighbor discrete Laplacian variance over interior pixels).
///
/// Note: This is a **buffer-level** primitive only. It does not decode RAW sensor
/// data or perform ML face/eye detection.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct FocusScore {
    pub score: f64,
    pub width: usize,
    pub height: usize,
}

/// Computes a deterministic Laplacian-variance focus score over an 8-bit grayscale
/// pixel buffer (`luma`) of dimensions `width` x `height` (row-major).
///
/// Returns `None` when:
/// - `width < 3` or `height < 3` (no interior pixels for a 3x3 neighborhood),
/// - `width * height` overflows `usize`, or
/// - `luma.len() != width * height`.
///
/// A completely flat buffer produces `score == 0.0`.
#[must_use]
pub fn compute_grayscale_focus_score(
    luma: &[u8],
    width: usize,
    height: usize,
) -> Option<FocusScore> {
    if width < 3 || height < 3 {
        return None;
    }

    let expected_len = width.checked_mul(height)?;
    if luma.len() != expected_len {
        return None;
    }

    let mut sum = 0.0_f64;
    let mut sum_sq = 0.0_f64;
    let mut count = 0_usize;

    for y in 1..(height - 1) {
        let row_above = (y - 1) * width;
        let row_curr = y * width;
        let row_below = (y + 1) * width;

        for x in 1..(width - 1) {
            let center = i32::from(*luma.get(row_curr + x)?);
            let up = i32::from(*luma.get(row_above + x)?);
            let down = i32::from(*luma.get(row_below + x)?);
            let left = i32::from(*luma.get(row_curr + x - 1)?);
            let right = i32::from(*luma.get(row_curr + x + 1)?);

            let laplacian = f64::from(up + down + left + right - 4 * center);
            sum += laplacian;
            sum_sq += laplacian * laplacian;
            count += 1;
        }
    }

    if count == 0 {
        return None;
    }

    let n = count as f64;
    let mean = sum / n;
    let variance = (sum_sq / n - mean * mean).max(0.0);
    if !variance.is_finite() {
        return None;
    }

    // Round deterministically to 2 decimal places for clean, reproducible serialization.
    let rounded = (variance * 100.0).round() / 100.0;

    Some(FocusScore {
        score: rounded,
        width,
        height,
    })
}

/// Decodes a JPEG byte stream into an 8-bit grayscale (`ColorSpace::Luma`) buffer
/// and `(width, height)`.
///
/// Returns `None` gracefully on empty, truncated, or undecodable JPEG streams.
#[must_use]
pub fn decode_jpeg_to_luma(jpeg_bytes: &[u8]) -> Option<(Vec<u8>, usize, usize)> {
    if jpeg_bytes.is_empty() {
        return None;
    }

    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::Luma);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg_bytes), options);
    let luma = decoder.decode().ok()?;
    let (width, height) = decoder.dimensions()?;
    let expected_len = width.checked_mul(height)?;
    if luma.len() != expected_len {
        return None;
    }
    Some((luma, width, height))
}

// PT-BR: Decodifica um fluxo de bytes JPEG em um buffer RGB de 8 bits e dimensões `(width, height)`.
// EN-GB: Decodes a JPEG byte stream into an 8-bit RGB pixel buffer and `(width, height)`.
// AI-CTX: Returns None gracefully on empty, truncated, or undecodable JPEG streams.
#[must_use]
pub fn decode_jpeg_to_rgb(jpeg_bytes: &[u8]) -> Option<(Vec<u8>, usize, usize)> {
    if jpeg_bytes.is_empty() {
        return None;
    }

    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg_bytes), options);
    let rgb = decoder.decode().ok()?;
    let (width, height) = decoder.dimensions()?;
    if width == 0 || height == 0 {
        return None;
    }
    let pixel_count = width.checked_mul(height)?;
    let expected_rgb_len = pixel_count.checked_mul(3)?;
    if rgb.len() == expected_rgb_len {
        Some((rgb, width, height))
    } else if rgb.len() == pixel_count {
        // PT-BR: Expande JPEGs em tons de cinza (1 canal) para buffer RGB de 3 canais.
        // EN-GB: Expands 1-channel grayscale JPEGs into a 3-channel RGB buffer.
        // AI-CTX: Matches retouch::decode_jpeg_to_rgb so Lightroom AI handles grayscale previews cleanly.
        let mut expanded = Vec::with_capacity(expected_rgb_len);
        for v in rgb {
            expanded.push(v);
            expanded.push(v);
            expanded.push(v);
        }
        Some((expanded, width, height))
    } else {
        None
    }
}

/// Decodes an embedded JPEG byte stream to 8-bit grayscale (`ColorSpace::Luma`)
/// and computes [`compute_grayscale_focus_score`].
///
/// Returns `None` gracefully on empty, truncated, or undecodable JPEG streams,
/// or when decoded dimensions are smaller than `3x3`.
#[must_use]
pub fn compute_jpeg_preview_focus_score(jpeg_bytes: &[u8]) -> Option<FocusScore> {
    let (luma, width, height) = decode_jpeg_to_luma(jpeg_bytes)?;
    compute_grayscale_focus_score(&luma, width, height)
}

/// Computes focus sharpness inside a normalized `mwg-rs` [`FaceRegion`] crop of a
/// decoded 8-bit grayscale buffer.
///
/// Coordinates are clamped to `[0, img_width]` and `[0, img_height]`; returns `None`
/// if the resulting crop is smaller than `3x3` or the buffer dimensions mismatch.
#[must_use]
pub fn compute_region_focus_score(
    luma: &[u8],
    img_width: usize,
    img_height: usize,
    region: &FaceRegion,
) -> Option<FocusScore> {
    let expected_len = img_width.checked_mul(img_height)?;
    if luma.len() != expected_len || img_width < 3 || img_height < 3 {
        return None;
    }
    if !region.x.is_finite()
        || !region.y.is_finite()
        || !region.w.is_finite()
        || !region.h.is_finite()
        || region.w <= 0.0
        || region.h <= 0.0
    {
        return None;
    }

    let w_f = img_width as f64;
    let h_f = img_height as f64;
    let left = ((region.x - region.w / 2.0) * w_f).round().clamp(0.0, w_f) as usize;
    let right = ((region.x + region.w / 2.0) * w_f).round().clamp(0.0, w_f) as usize;
    let top = ((region.y - region.h / 2.0) * h_f).round().clamp(0.0, h_f) as usize;
    let bottom = ((region.y + region.h / 2.0) * h_f).round().clamp(0.0, h_f) as usize;

    let crop_w = right.checked_sub(left)?;
    let crop_h = bottom.checked_sub(top)?;
    if crop_w < 3 || crop_h < 3 {
        return None;
    }

    let mut crop = Vec::with_capacity(crop_w.checked_mul(crop_h)?);
    for y in top..bottom {
        let row_start = y * img_width + left;
        crop.extend_from_slice(luma.get(row_start..row_start + crop_w)?);
    }

    compute_grayscale_focus_score(&crop, crop_w, crop_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_buffer_scores_zero() {
        let flat = vec![128_u8; 8 * 8];
        let result = compute_grayscale_focus_score(&flat, 8, 8).expect("8x8 flat buffer is valid");
        assert_eq!(result.width, 8);
        assert_eq!(result.height, 8);
        assert!((result.score - 0.0).abs() < f64::EPSILON);
    }

    #[test]
    fn high_frequency_checkerboard_scores_higher_than_smooth_gradient() {
        let width = 16;
        let height = 16;

        let mut gradient = Vec::with_capacity(width * height);
        let mut checkerboard = Vec::with_capacity(width * height);

        for y in 0..height {
            for x in 0..width {
                // Smooth stepped gradient across X and Y.
                gradient.push(((x * 8 + y * 4) % 256) as u8);
                // High-frequency alternating checkerboard.
                let val = if (x + y) % 2 == 0 { 0_u8 } else { 255_u8 };
                checkerboard.push(val);
            }
        }

        let grad_score = compute_grayscale_focus_score(&gradient, width, height)
            .expect("gradient buffer is valid");
        let check_score = compute_grayscale_focus_score(&checkerboard, width, height)
            .expect("checkerboard buffer is valid");

        assert!(
            check_score.score > grad_score.score,
            "expected checkerboard ({}) > gradient ({})",
            check_score.score,
            grad_score.score
        );
        // Deterministic repeat call check.
        assert_eq!(
            compute_grayscale_focus_score(&checkerboard, width, height),
            Some(check_score)
        );
    }

    #[test]
    fn tiny_buffers_return_none() {
        assert_eq!(compute_grayscale_focus_score(&[], 0, 0), None);
        assert_eq!(compute_grayscale_focus_score(&[1, 2, 3, 4], 2, 2), None);
        assert_eq!(compute_grayscale_focus_score(&[1; 6], 3, 2), None);
        assert_eq!(compute_grayscale_focus_score(&[1; 6], 2, 3), None);
    }

    #[test]
    fn dimension_mismatch_and_overflow_return_none() {
        assert_eq!(compute_grayscale_focus_score(&[0; 10], 4, 4), None);
        assert_eq!(compute_grayscale_focus_score(&[0; 20], 4, 4), None);
        assert_eq!(compute_grayscale_focus_score(&[0; 9], usize::MAX, 3), None);
    }

    fn synthetic_8x8_grayscale_jpeg(entropy_bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        // SOI
        out.extend_from_slice(&[0xFF, 0xD8]);
        // APP0 (JFIF 1.1)
        out.extend_from_slice(&[
            0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00, 0x01,
            0x00, 0x01, 0x00, 0x00,
        ]);
        // DQT (table 0: DC=1, AC=127 so AC=+1 yields strong luma contrast after IDCT)
        out.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x43, 0x00, 1_u8]);
        out.extend_from_slice(&[127_u8; 63]);
        // SOF0 (8-bit, 8x8, 1 component)
        out.extend_from_slice(&[
            0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x08, 0x00, 0x08, 0x01, 0x01, 0x11, 0x00,
        ]);
        // DHT DC table 0: 1 code of length 2 -> symbol 0x00 (DC diff = 0, bits "00")
        out.extend_from_slice(&[
            0xFF, 0xC4, 0x00, 0x14, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ]);
        // DHT AC table 0: len1 -> 0x00 (EOB, "0"), len2 -> 0x01 (run=0, cat=1, "10")
        out.extend_from_slice(&[
            0xFF, 0xC4, 0x00, 0x15, 0x10, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
        ]);
        // SOS (1 component)
        out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
        // Entropy-coded scan data
        out.extend_from_slice(entropy_bytes);
        // EOI
        out.extend_from_slice(&[0xFF, 0xD9]);
        out
    }

    #[test]
    fn decodes_synthetic_jpeg_to_luma_and_scores_focus() {
        // Flat 8x8 block: DC=0 ("00") + EOB ("0") + pad ("11111") => 0x1F.
        let flat_jpeg = synthetic_8x8_grayscale_jpeg(&[0x1F]);
        let flat_focus =
            compute_jpeg_preview_focus_score(&flat_jpeg).expect("flat 8x8 JPEG should decode");
        assert_eq!(flat_focus.width, 8);
        assert_eq!(flat_focus.height, 8);
        assert!((flat_focus.score - 0.0).abs() < f64::EPSILON);

        // Textured 8x8 block: DC=0 ("00") + AC(0,1)=+1 ("10" + "1") + EOB ("0") + pad ("11") => 0x2B.
        let textured_jpeg = synthetic_8x8_grayscale_jpeg(&[0x2B]);
        let textured_focus = compute_jpeg_preview_focus_score(&textured_jpeg)
            .expect("textured 8x8 JPEG should decode");
        assert_eq!(textured_focus.width, 8);
        assert_eq!(textured_focus.height, 8);
        assert!(textured_focus.score > flat_focus.score);
    }

    // PT-BR: Garante que decode_jpeg_to_rgb expanda JPEGs em tons de cinza para RGB de 3 canais.
    // EN-GB: Ensures decode_jpeg_to_rgb expands 1-channel grayscale JPEGs into 3-channel RGB.
    // AI-CTX: Regression test for bug uncovered during synthetic E2E validation with Lightroom AI.
    #[test]
    fn decodes_grayscale_jpeg_to_rgb_by_expanding_luma() {
        let textured_jpeg = synthetic_8x8_grayscale_jpeg(&[0x2B]);
        let (rgb, width, height) =
            decode_jpeg_to_rgb(&textured_jpeg).expect("grayscale JPEG should expand to RGB");
        assert_eq!((width, height), (8, 8));
        assert_eq!(rgb.len(), 8 * 8 * 3);
        for px in rgb.as_chunks::<3>().0 {
            assert_eq!(px[0], px[1]);
            assert_eq!(px[1], px[2]);
        }
    }

    #[test]
    fn undecodable_and_truncated_jpegs_return_none_gracefully() {
        assert_eq!(compute_jpeg_preview_focus_score(&[]), None);
        assert_eq!(compute_jpeg_preview_focus_score(b"not a jpeg"), None);
        let valid = synthetic_8x8_grayscale_jpeg(&[0x1F]);
        // Truncate before EOI / mid-header.
        assert_eq!(compute_jpeg_preview_focus_score(&valid[..20]), None);
    }

    #[test]
    fn scores_sharp_face_region_higher_than_smooth_region() {
        let width = 16;
        let height = 16;
        let mut luma = vec![128_u8; width * height];

        // Left half (x in 0..8): flat/smooth 128.
        // Right half (x in 8..16, y in 0..16): high-frequency checkerboard.
        for y in 0..height {
            for x in 8..width {
                luma[y * width + x] = if (x + y) % 2 == 0 { 0 } else { 255 };
            }
        }

        let smooth_region = FaceRegion {
            x: 0.25,
            y: 0.5,
            w: 0.5,
            h: 0.75,
        };
        let sharp_region = FaceRegion {
            x: 0.75,
            y: 0.5,
            w: 0.5,
            h: 0.75,
        };

        let smooth_score = compute_region_focus_score(&luma, width, height, &smooth_region)
            .expect("smooth crop >= 3x3 should score");
        let sharp_score = compute_region_focus_score(&luma, width, height, &sharp_region)
            .expect("sharp crop >= 3x3 should score");

        assert!((smooth_score.score - 0.0).abs() < f64::EPSILON);
        assert!(sharp_score.score > smooth_score.score);

        // Edge-clamped region still works if resulting crop is >= 3x3, and tiny crop returns None.
        let tiny_region = FaceRegion {
            x: 0.5,
            y: 0.5,
            w: 0.05,
            h: 0.05,
        };
        assert_eq!(
            compute_region_focus_score(&luma, width, height, &tiny_region),
            None
        );
    }
}
