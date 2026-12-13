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
/// data or perform face/eye detection.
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

/// Decodes an embedded JPEG byte stream to 8-bit grayscale (`ColorSpace::Luma`)
/// and computes [`compute_grayscale_focus_score`].
///
/// Returns `None` gracefully on empty, truncated, or undecodable JPEG streams,
/// or when decoded dimensions are smaller than `3x3`.
#[must_use]
pub fn compute_jpeg_preview_focus_score(jpeg_bytes: &[u8]) -> Option<FocusScore> {
    if jpeg_bytes.is_empty() {
        return None;
    }

    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::Luma);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg_bytes), options);
    let luma = decoder.decode().ok()?;
    let (width, height) = decoder.dimensions()?;
    compute_grayscale_focus_score(&luma, width, height)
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

    #[test]
    fn undecodable_and_truncated_jpegs_return_none_gracefully() {
        assert_eq!(compute_jpeg_preview_focus_score(&[]), None);
        assert_eq!(compute_jpeg_preview_focus_score(b"not a jpeg"), None);
        let valid = synthetic_8x8_grayscale_jpeg(&[0x1F]);
        // Truncate before EOI / mid-header.
        assert_eq!(compute_jpeg_preview_focus_score(&valid[..20]), None);
    }
}
