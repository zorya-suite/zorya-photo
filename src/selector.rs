use crate::model::{
    normalize_extension, BurstGroup, DuplicateGroup, EvaluatedPhoto, PhotoCandidate,
    RejectionReason, SelectionCriteria, SelectionDecision, SelectionReport,
    DEFAULT_ALLOWED_EXTENSIONS,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Evaluates a single `PhotoCandidate` deterministically against `SelectionCriteria`.
#[must_use]
pub fn evaluate_candidate(
    candidate: &PhotoCandidate,
    criteria: &SelectionCriteria,
) -> EvaluatedPhoto {
    let mut reasons = Vec::new();

    if !candidate.has_allowed_extension(&criteria.allowed_extensions) {
        reasons.push(RejectionReason::UnsupportedExtension);
    }

    if criteria.reject_empty && candidate.byte_size == 0 {
        reasons.push(RejectionReason::EmptyFile);
    }

    if candidate.byte_size < criteria.min_bytes {
        reasons.push(RejectionReason::BelowMinSize);
    }

    if criteria
        .max_bytes
        .is_some_and(|max| candidate.byte_size > max)
    {
        reasons.push(RejectionReason::AboveMaxSize);
    }

    if !matches_xmp_filters(candidate, criteria) {
        reasons.push(RejectionReason::XmpFilterMismatch);
    }

    let decision = if reasons.is_empty() {
        SelectionDecision::Keep
    } else {
        SelectionDecision::Reject(reasons)
    };

    EvaluatedPhoto {
        candidate: candidate.clone(),
        decision,
    }
}

/// Evaluates optional XMP criteria (`min_rating`, `required_label`, `required_subject`)
/// against [`PhotoCandidate::effective_xmp_summary`] (sidecar `.xmp` takes precedence
/// over embedded XMP).
///
/// Returns `true` immediately when no XMP filter is enabled, preserving v0.1 behavior.
/// Label and subject comparisons trim surrounding whitespace and match ASCII case-insensitively.
fn matches_xmp_filters(candidate: &PhotoCandidate, criteria: &SelectionCriteria) -> bool {
    let any_xmp_filter_enabled = criteria.min_rating.is_some()
        || criteria.required_label.is_some()
        || criteria.required_subject.is_some();

    if !any_xmp_filter_enabled {
        return true;
    }

    let Some(summary) = candidate.effective_xmp_summary() else {
        return false;
    };

    if let Some(min_rating) = criteria.min_rating {
        if !summary.rating.is_some_and(|rating| rating >= min_rating) {
            return false;
        }
    }

    if let Some(required_label) = criteria.required_label.as_deref() {
        let needle = required_label.trim();
        if !summary
            .label
            .as_deref()
            .is_some_and(|label| label.trim().eq_ignore_ascii_case(needle))
        {
            return false;
        }
    }

    if let Some(required_subject) = criteria.required_subject.as_deref() {
        let needle = required_subject.trim();
        if !summary
            .subjects
            .iter()
            .any(|subject| subject.trim().eq_ignore_ascii_case(needle))
        {
            return false;
        }
    }

    true
}

/// Groups candidates sharing the same embedded JPEG preview hash AND byte length
/// (groups of 2 or more). Candidates without an embedded preview are never grouped.
///
/// Output is deterministic: groups are sorted by `(preview_hash, preview_len)` ascending,
/// and paths within each group are sorted ascending. Report-only; does not alter decisions.
#[must_use]
pub fn detect_duplicate_groups(candidates: &[PhotoCandidate]) -> Vec<DuplicateGroup> {
    let mut buckets: BTreeMap<(u64, usize), Vec<PathBuf>> = BTreeMap::new();

    for candidate in candidates {
        if let (Some(preview), Some(hash)) = (candidate.embedded_preview, candidate.preview_hash) {
            buckets
                .entry((hash, preview.byte_len))
                .or_default()
                .push(candidate.path.clone());
        }
    }

    buckets
        .into_iter()
        .filter_map(|((preview_hash, preview_len), mut paths)| {
            if paths.len() >= 2 {
                paths.sort();
                Some(DuplicateGroup {
                    preview_hash,
                    preview_len,
                    paths,
                })
            } else {
                None
            }
        })
        .collect()
}

/// Splits a file stem into `(non_empty_non_numeric_prefix, trailing_number)`.
///
/// Returns `None` for non-numeric stems (`portrait`) or all-numeric stems (`1201`).
fn split_burst_stem(stem: &str) -> Option<(&str, u64)> {
    let trimmed = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    let prefix_len = trimmed.len();
    if prefix_len == 0 || prefix_len == stem.len() {
        return None;
    }
    let digits = stem.get(prefix_len..)?;
    let number = digits.parse::<u64>().ok()?;
    Some((trimmed, number))
}

/// Groups photo candidates in the same parent directory whose file stems share a
/// non-numeric prefix followed by a trailing numeric sequence (e.g. `IMG_1201`,
/// `IMG_1202`, `IMG_1203` -> prefix `IMG_`), with `>= 2` members.
///
/// Only candidates with recognized photo extensions (`DEFAULT_ALLOWED_EXTENSIONS`) are
/// considered so sidecar `.xmp` or `.txt` files never create false bursts with a single RAW.
///
/// Limitation: groups purely by filename sequence within a directory without inspecting EXIF
/// capture timestamps (e.g. `DSC_0001` and `DSC_0002` in the same folder are grouped even if
/// captured on different days). Report-only; does not alter `Keep`/`Reject` decisions.
///
/// Output is deterministic: groups sorted by `(directory, prefix)`, members sorted by
/// `(number, path)`.
#[must_use]
pub fn detect_burst_groups(candidates: &[PhotoCandidate]) -> Vec<BurstGroup> {
    let mut buckets: BTreeMap<(PathBuf, String), Vec<(u64, PathBuf)>> = BTreeMap::new();

    for candidate in candidates {
        let is_photo = candidate.extension.as_deref().is_some_and(|ext| {
            DEFAULT_ALLOWED_EXTENSIONS.contains(&normalize_extension(ext).as_str())
        });
        if !is_photo {
            continue;
        }

        let Some(stem) = candidate.path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some((prefix, number)) = split_burst_stem(stem) else {
            continue;
        };
        let directory = candidate
            .path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();

        buckets
            .entry((directory, prefix.to_string()))
            .or_default()
            .push((number, candidate.path.clone()));
    }

    buckets
        .into_iter()
        .filter_map(|((directory, prefix), mut members)| {
            if members.len() < 2 {
                return None;
            }
            members.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            let numbers = members.iter().map(|(n, _)| *n).collect();
            let paths = members.into_iter().map(|(_, p)| p).collect();
            Some(BurstGroup {
                directory,
                prefix,
                numbers,
                paths,
            })
        })
        .collect()
}

/// Evaluates all candidates against `criteria` and produces a deterministic `SelectionReport`.
#[must_use]
pub fn evaluate_candidates(
    candidates: &[PhotoCandidate],
    criteria: &SelectionCriteria,
) -> SelectionReport {
    let items: Vec<EvaluatedPhoto> = candidates
        .iter()
        .map(|candidate| evaluate_candidate(candidate, criteria))
        .collect();

    let kept = items.iter().filter(|item| item.decision.is_keep()).count();
    let total_scanned = items.len();
    let rejected = total_scanned - kept;
    let duplicate_groups = detect_duplicate_groups(candidates);
    let duplicate_group_count = duplicate_groups.len();
    let burst_groups = detect_burst_groups(candidates);
    let burst_group_count = burst_groups.len();

    SelectionReport {
        total_scanned,
        kept,
        rejected,
        duplicate_group_count,
        duplicate_groups,
        burst_group_count,
        burst_groups,
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn make_candidate(name: &str, ext: Option<&str>, byte_size: u64) -> PhotoCandidate {
        PhotoCandidate {
            path: PathBuf::from(name),
            file_name: name.to_string(),
            extension: ext.map(str::to_string),
            byte_size,
            embedded_preview: None,
            preview_hash: None,
            focus_score: None,
            face_regions: None,
            face_focus_scores: None,
            embedded_xmp: None,
            xmp_summary: None,
            sidecar_xmp: None,
            sidecar_xmp_summary: None,
        }
    }

    #[test]
    fn keeps_supported_extensions_case_insensitively() {
        let criteria = SelectionCriteria::default();
        let candidates = vec![
            make_candidate("shot_01.CR3", Some("CR3"), 4096),
            make_candidate("shot_02.jpg", Some("jpg"), 2048),
            make_candidate("notes.txt", Some("txt"), 512),
            make_candidate("no_ext", None, 512),
        ];

        let report = evaluate_candidates(&candidates, &criteria);
        assert_eq!(report.total_scanned, 4);
        assert_eq!(report.kept, 2);
        assert_eq!(report.rejected, 2);
        assert_eq!(report.total_scanned, report.kept + report.rejected);

        assert!(report.items[0].decision.is_keep());
        assert!(report.items[1].decision.is_keep());
        assert_eq!(
            report.items[2].decision,
            SelectionDecision::Reject(vec![RejectionReason::UnsupportedExtension])
        );
        assert_eq!(
            report.items[3].decision,
            SelectionDecision::Reject(vec![RejectionReason::UnsupportedExtension])
        );
    }

    #[test]
    fn rejects_empty_and_below_min_size_files() {
        let criteria = SelectionCriteria {
            min_bytes: 500,
            ..SelectionCriteria::default()
        };

        let empty_raw = make_candidate("empty.dng", Some("dng"), 0);
        let tiny_png = make_candidate("tiny.png", Some("png"), 128);
        let valid_tif = make_candidate("valid.tif", Some("tif"), 500);

        let report = evaluate_candidates(&[empty_raw, tiny_png, valid_tif], &criteria);

        assert_eq!(report.total_scanned, 3);
        assert_eq!(report.kept, 1);
        assert_eq!(report.rejected, 2);
        assert_eq!(report.total_scanned, report.kept + report.rejected);

        assert_eq!(
            report.items[0].decision,
            SelectionDecision::Reject(vec![
                RejectionReason::EmptyFile,
                RejectionReason::BelowMinSize,
            ])
        );
        assert_eq!(
            report.items[1].decision,
            SelectionDecision::Reject(vec![RejectionReason::BelowMinSize])
        );
        assert!(report.items[2].decision.is_keep());
    }

    #[test]
    fn rejects_files_above_max_bytes() {
        let criteria = SelectionCriteria {
            max_bytes: Some(1000),
            ..SelectionCriteria::default()
        };

        let oversized = make_candidate("large.tiff", Some("tiff"), 1001);
        let exact = make_candidate("exact.jpeg", Some("jpeg"), 1000);

        let report = evaluate_candidates(&[oversized, exact], &criteria);
        assert_eq!(report.total_scanned, 2);
        assert_eq!(report.kept, 1);
        assert_eq!(report.rejected, 1);
        assert_eq!(
            report.items[0].decision,
            SelectionDecision::Reject(vec![RejectionReason::AboveMaxSize])
        );
        assert!(report.items[1].decision.is_keep());
    }

    #[test]
    fn no_xmp_filters_keeps_candidates_without_summary() {
        let criteria = SelectionCriteria::default();
        let no_xmp = make_candidate("plain.cr3", Some("cr3"), 4096);
        let evaluated = evaluate_candidate(&no_xmp, &criteria);
        assert!(evaluated.decision.is_keep());
    }

    #[test]
    fn filters_by_min_rating_inclusive_and_rejects_missing_summary() {
        use crate::model::XmpSummary;

        let criteria = SelectionCriteria {
            min_rating: Some(4),
            ..SelectionCriteria::default()
        };

        let mut exact = make_candidate("exact_4.cr3", Some("cr3"), 1024);
        exact.xmp_summary = Some(XmpSummary {
            rating: Some(4),
            ..XmpSummary::default()
        });

        let mut low = make_candidate("low_3.cr3", Some("cr3"), 1024);
        low.xmp_summary = Some(XmpSummary {
            rating: Some(3),
            ..XmpSummary::default()
        });

        let missing = make_candidate("missing.cr3", Some("cr3"), 1024);

        let report = evaluate_candidates(&[exact, low, missing], &criteria);
        assert_eq!(report.total_scanned, 3);
        assert_eq!(report.kept, 1);
        assert_eq!(report.rejected, 2);
        assert_eq!(report.total_scanned, report.kept + report.rejected);
        assert!(report.items[0].decision.is_keep());
        assert_eq!(
            report.items[1].decision,
            SelectionDecision::Reject(vec![RejectionReason::XmpFilterMismatch])
        );
        assert_eq!(
            report.items[2].decision,
            SelectionDecision::Reject(vec![RejectionReason::XmpFilterMismatch])
        );
    }

    #[test]
    fn filters_by_case_insensitive_label_and_subject_with_sidecar_precedence() {
        use crate::model::XmpSummary;

        let criteria = SelectionCriteria {
            min_rating: Some(4),
            required_label: Some(String::from("  green ")),
            required_subject: Some(String::from("ALPINE")),
            ..SelectionCriteria::default()
        };

        // Embedded rating=2 / Yellow, but sidecar overrides to rating=5 / Green / alpine -> Keep.
        let mut overridden = make_candidate("overridden.cr3", Some("cr3"), 2048);
        overridden.xmp_summary = Some(XmpSummary {
            rating: Some(2),
            label: Some(String::from("Yellow")),
            subjects: vec![String::from("urban")],
            ..XmpSummary::default()
        });
        overridden.sidecar_xmp_summary = Some(XmpSummary {
            rating: Some(5),
            label: Some(String::from("Green")),
            subjects: vec![String::from("dawn"), String::from("alpine")],
            ..XmpSummary::default()
        });

        // Missing required subject -> Reject.
        let mut wrong_subject = make_candidate("wrong_subject.dng", Some("dng"), 2048);
        wrong_subject.xmp_summary = Some(XmpSummary {
            rating: Some(5),
            label: Some(String::from("Green")),
            subjects: vec![String::from("portrait")],
            ..XmpSummary::default()
        });

        let report = evaluate_candidates(&[overridden, wrong_subject], &criteria);
        assert_eq!(report.total_scanned, 2);
        assert_eq!(report.kept, 1);
        assert_eq!(report.rejected, 1);
        assert!(report.items[0].decision.is_keep());
        assert_eq!(
            report.items[1].decision,
            SelectionDecision::Reject(vec![RejectionReason::XmpFilterMismatch])
        );
    }

    #[test]
    fn detects_exact_duplicate_preview_groups_deterministically_without_altering_decisions() {
        use crate::model::EmbeddedJpegPreviewInfo;

        let mut dup_b = make_candidate("b_shot.cr3", Some("cr3"), 4096);
        dup_b.embedded_preview = Some(EmbeddedJpegPreviewInfo {
            offset: 8,
            byte_len: 512,
        });
        dup_b.preview_hash = Some(0x2000);

        let mut dup_a = make_candidate("a_shot.dng", Some("dng"), 4096);
        dup_a.embedded_preview = Some(EmbeddedJpegPreviewInfo {
            offset: 16,
            byte_len: 512,
        });
        dup_a.preview_hash = Some(0x2000);

        // Same hash as dup_a/dup_b, but different byte_len -> must NOT be grouped with them.
        let mut same_hash_diff_len = make_candidate("c_diff_len.tiff", Some("tiff"), 4096);
        same_hash_diff_len.embedded_preview = Some(EmbeddedJpegPreviewInfo {
            offset: 8,
            byte_len: 513,
        });
        same_hash_diff_len.preview_hash = Some(0x2000);

        // Earlier hash group (0x1000 < 0x2000) to verify deterministic hash sorting.
        let mut early_2 = make_candidate("z_early.cr3", Some("cr3"), 2048);
        early_2.embedded_preview = Some(EmbeddedJpegPreviewInfo {
            offset: 4,
            byte_len: 256,
        });
        early_2.preview_hash = Some(0x1000);

        let mut early_1 = make_candidate("m_early.cr3", Some("cr3"), 2048);
        early_1.embedded_preview = Some(EmbeddedJpegPreviewInfo {
            offset: 4,
            byte_len: 256,
        });
        early_1.preview_hash = Some(0x1000);

        // Unique preview and no-preview candidates -> never grouped.
        let mut unique = make_candidate("unique.cr3", Some("cr3"), 3000);
        unique.embedded_preview = Some(EmbeddedJpegPreviewInfo {
            offset: 4,
            byte_len: 256,
        });
        unique.preview_hash = Some(0x3000);

        let no_preview_1 = make_candidate("no_prev_1.dng", Some("dng"), 1024);
        let no_preview_2 = make_candidate("no_prev_2.dng", Some("dng"), 1024);

        let report = evaluate_candidates(
            &[
                dup_b,
                same_hash_diff_len,
                early_2,
                dup_a,
                unique,
                early_1,
                no_preview_1,
                no_preview_2,
            ],
            &SelectionCriteria::default(),
        );

        // Decisions remain untouched (report-only, no auto-rejection).
        assert_eq!(report.total_scanned, 8);
        assert_eq!(report.kept, 8);
        assert_eq!(report.rejected, 0);

        assert_eq!(report.duplicate_group_count, 2);
        assert_eq!(report.duplicate_groups.len(), 2);

        // Group 0: hash 0x1000, paths sorted ascending.
        assert_eq!(report.duplicate_groups[0].preview_hash, 0x1000);
        assert_eq!(report.duplicate_groups[0].preview_len, 256);
        assert_eq!(
            report.duplicate_groups[0].paths,
            vec![PathBuf::from("m_early.cr3"), PathBuf::from("z_early.cr3")]
        );

        // Group 1: hash 0x2000, len 512 (excludes 513-byte same_hash_diff_len).
        assert_eq!(report.duplicate_groups[1].preview_hash, 0x2000);
        assert_eq!(report.duplicate_groups[1].preview_len, 512);
        assert_eq!(
            report.duplicate_groups[1].paths,
            vec![PathBuf::from("a_shot.dng"), PathBuf::from("b_shot.cr3")]
        );
    }

    #[test]
    fn detects_filename_burst_groups_deterministically_without_altering_decisions_or_duplicates() {
        use crate::model::EmbeddedJpegPreviewInfo;

        let mut c3 = make_candidate("dir_b/IMG_1203.cr3", Some("cr3"), 2048);
        c3.embedded_preview = Some(EmbeddedJpegPreviewInfo {
            offset: 4,
            byte_len: 128,
        });
        c3.preview_hash = Some(0x9999);

        let mut c1 = make_candidate("dir_b/IMG_1201.cr3", Some("cr3"), 2048);
        c1.embedded_preview = Some(EmbeddedJpegPreviewInfo {
            offset: 4,
            byte_len: 128,
        });
        c1.preview_hash = Some(0x9999);

        let c2 = make_candidate("dir_b/IMG_1202.cr3", Some("cr3"), 2048);

        // Different directory -> separate group (or singleton if only 1).
        let other_dir_1 = make_candidate("dir_a/IMG_1204.cr3", Some("cr3"), 2048);
        let other_dir_2 = make_candidate("dir_a/IMG_1205.cr3", Some("cr3"), 2048);

        // Different prefix in dir_b -> singleton excluded.
        let diff_prefix = make_candidate("dir_b/DSC_1204.cr3", Some("cr3"), 2048);

        // Non-numeric and all-numeric stems -> excluded.
        let non_numeric = make_candidate("dir_b/portrait.cr3", Some("cr3"), 2048);
        let all_numeric = make_candidate("dir_b/1201.cr3", Some("cr3"), 2048);

        // Sidecar .xmp with matching stem -> ignored so a single RAW + .xmp isn't a burst.
        let single_raw = make_candidate("dir_b/SOLO_0001.cr3", Some("cr3"), 2048);
        let single_xmp = make_candidate("dir_b/SOLO_0001.xmp", Some("xmp"), 512);

        let report = evaluate_candidates(
            &[
                c3,
                other_dir_2,
                c1,
                diff_prefix,
                non_numeric,
                all_numeric,
                c2,
                other_dir_1,
                single_raw,
                single_xmp,
            ],
            &SelectionCriteria::default(),
        );

        // Keep/Reject decisions and duplicate_groups remain completely unaffected.
        assert_eq!(report.total_scanned, 10);
        assert_eq!(report.kept, 9);
        assert_eq!(report.rejected, 1);
        assert_eq!(report.duplicate_group_count, 1);

        // Deterministic ordering by (directory, prefix): dir_a/IMG_ then dir_b/IMG_.
        assert_eq!(report.burst_group_count, 2);
        assert_eq!(report.burst_groups[0].directory, PathBuf::from("dir_a"));
        assert_eq!(report.burst_groups[0].prefix, "IMG_");
        assert_eq!(report.burst_groups[0].numbers, vec![1204, 1205]);
        assert_eq!(
            report.burst_groups[0].paths,
            vec![
                PathBuf::from("dir_a/IMG_1204.cr3"),
                PathBuf::from("dir_a/IMG_1205.cr3")
            ]
        );

        assert_eq!(report.burst_groups[1].directory, PathBuf::from("dir_b"));
        assert_eq!(report.burst_groups[1].prefix, "IMG_");
        assert_eq!(report.burst_groups[1].numbers, vec![1201, 1202, 1203]);
        assert_eq!(
            report.burst_groups[1].paths,
            vec![
                PathBuf::from("dir_b/IMG_1201.cr3"),
                PathBuf::from("dir_b/IMG_1202.cr3"),
                PathBuf::from("dir_b/IMG_1203.cr3"),
            ]
        );
    }
}
