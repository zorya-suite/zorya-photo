use crate::model::{
    EvaluatedPhoto, PhotoCandidate, RejectionReason, SelectionCriteria, SelectionDecision,
    SelectionReport,
};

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

    SelectionReport {
        total_scanned,
        kept,
        rejected,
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
}
