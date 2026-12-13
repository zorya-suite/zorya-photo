/// Sharpness/focus score computed over a decoded 8-bit grayscale pixel buffer.
///
/// Higher `score` values indicate stronger high-frequency edge/detail variance
/// (computed via 4-neighbor discrete Laplacian variance over interior pixels).
///
/// Note: This is a **buffer-level** primitive only. It does not decode JPEG previews,
/// decode RAW sensor data, or perform face/eye detection.
#[derive(Debug, Clone, Copy, PartialEq)]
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

    Some(FocusScore {
        score: variance,
        width,
        height,
    })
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
}
