use crate::model::{SelectionDecision, SelectionReport};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static CSV_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// CSV header row for [`render_selection_csv`].
pub const SELECTION_CSV_HEADER: &str =
    "file_name,path,decision,rejection_reasons,rating,label,focus_score,exif_datetime_original,favorite";

/// Errors returned when safely writing a selection CSV report to disk.
#[derive(Debug)]
pub enum CsvExportError {
    InvalidOutputPath(PathBuf),
    MissingParentDirectory(PathBuf),
    TargetAlreadyExists(PathBuf),
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl fmt::Display for CsvExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOutputPath(path) => {
                write!(f, "invalid CSV output path: {}", path.display())
            }
            Self::MissingParentDirectory(path) => {
                write!(
                    f,
                    "parent directory does not exist for CSV output: {}",
                    path.display()
                )
            }
            Self::TargetAlreadyExists(path) => {
                write!(
                    f,
                    "CSV output file already exists (refusing to overwrite): {}",
                    path.display()
                )
            }
            Self::Io { path, source } => {
                write!(f, "I/O error writing CSV {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for CsvExportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::InvalidOutputPath(_)
            | Self::MissingParentDirectory(_)
            | Self::TargetAlreadyExists(_) => None,
        }
    }
}

/// Escapes a single CSV field according to RFC 4180 minimal rules:
/// quotes fields containing `,`, `"`, `\n`, or `\r`, and doubles internal `"` characters.
#[must_use]
pub fn escape_csv_field(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        let mut out = String::with_capacity(field.len() + 2);
        out.push('"');
        for ch in field.chars() {
            if ch == '"' {
                out.push_str("\"\"");
            } else {
                out.push(ch);
            }
        }
        out.push('"');
        out
    } else {
        field.to_string()
    }
}

/// Renders a [`SelectionReport`] as a deterministic RFC 4180 CSV string with LF line endings.
#[must_use]
pub fn render_selection_csv(report: &SelectionReport) -> String {
    let mut out = String::new();
    out.push_str(SELECTION_CSV_HEADER);
    out.push('\n');

    for item in &report.items {
        let cand = &item.candidate;
        let path_str = cand.path.display().to_string();

        let (decision_str, reasons_str) = match &item.decision {
            SelectionDecision::Keep => ("Keep", String::new()),
            SelectionDecision::Reject(reasons) => {
                let joined = reasons
                    .iter()
                    .map(|r| r.code())
                    .collect::<Vec<_>>()
                    .join(";");
                ("Reject", joined)
            }
        };

        let summary = cand.effective_xmp_summary();
        let rating_str = summary
            .and_then(|s| s.rating)
            .map(|r| r.to_string())
            .unwrap_or_default();
        let label_str = summary.and_then(|s| s.label.as_deref()).unwrap_or("");
        let focus_str = cand
            .focus_score
            .map(|f| format!("{:.2}", f.score))
            .unwrap_or_default();
        let exif_dt_str = cand.exif_datetime_original.as_deref().unwrap_or("");
        let favorite_str = if cand.favorite { "true" } else { "false" };

        let fields = [
            escape_csv_field(&cand.file_name),
            escape_csv_field(&path_str),
            escape_csv_field(decision_str),
            escape_csv_field(&reasons_str),
            escape_csv_field(&rating_str),
            escape_csv_field(label_str),
            escape_csv_field(&focus_str),
            escape_csv_field(exif_dt_str),
            escape_csv_field(favorite_str),
        ];

        out.push_str(&fields.join(","));
        out.push('\n');
    }

    out
}

/// Safely writes the CSV representation of `report` to `output_path` and returns the number
/// of data rows written.
///
/// Safety guarantees:
/// - Refuses to overwrite if `output_path` already exists ([`CsvExportError::TargetAlreadyExists`]).
/// - Requires the parent directory of `output_path` to already exist
///   ([`CsvExportError::MissingParentDirectory`]).
/// - Writes to a unique temporary file in the same directory (`create_new(true)` + flush +
///   `sync_all`) and atomically renames over `output_path`; cleans up the temp file on error.
/// - Never modifies source RAW or sidecar files.
pub fn write_selection_csv(
    report: &SelectionReport,
    output_path: &Path,
) -> Result<usize, CsvExportError> {
    let file_name = output_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| CsvExportError::InvalidOutputPath(output_path.to_path_buf()))?;

    let parent = match output_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };

    if !parent.is_dir() {
        return Err(CsvExportError::MissingParentDirectory(parent.to_path_buf()));
    }

    if output_path.exists() {
        return Err(CsvExportError::TargetAlreadyExists(
            output_path.to_path_buf(),
        ));
    }

    let csv_content = render_selection_csv(report);
    let seq = CSV_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!("{file_name}.tmp.{}.{seq}", std::process::id()));

    let result = (|| -> Result<(), CsvExportError> {
        let mut tmp_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|source| CsvExportError::Io {
                path: tmp_path.clone(),
                source,
            })?;

        tmp_file
            .write_all(csv_content.as_bytes())
            .map_err(|source| CsvExportError::Io {
                path: tmp_path.clone(),
                source,
            })?;
        tmp_file.flush().map_err(|source| CsvExportError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        tmp_file.sync_all().map_err(|source| CsvExportError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        drop(tmp_file);

        // Re-check before rename so a concurrent target creation is not overwritten.
        if output_path.exists() {
            return Err(CsvExportError::TargetAlreadyExists(
                output_path.to_path_buf(),
            ));
        }

        fs::rename(&tmp_path, output_path).map_err(|source| CsvExportError::Io {
            path: output_path.to_path_buf(),
            source,
        })?;

        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }

    result.map(|()| report.items.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::focus::FocusScore;
    use crate::model::{
        normalize_extension, EvaluatedPhoto, PhotoCandidate, RejectionReason, XmpSummary,
    };
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn sample_candidate(path: &str, ext: Option<&str>) -> PhotoCandidate {
        let pb = PathBuf::from(path);
        let file_name = pb
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        PhotoCandidate {
            path: pb,
            file_name,
            extension: ext.map(normalize_extension),
            byte_size: 2048,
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
    fn renders_csv_header_rows_escaping_and_empty_optional_fields() {
        let mut keep = sample_candidate("dir,1/\"hero\"_01.cr3", Some("cr3"));
        keep.sidecar_xmp_summary = Some(XmpSummary {
            rating: Some(5),
            label: Some(String::from("Top, \"Pick\"\nHero")),
            ..XmpSummary::default()
        });
        keep.focus_score = Some(FocusScore {
            score: 42.5,
            width: 320,
            height: 240,
        });
        keep.exif_datetime_original = Some(String::from("2026:05:01 12:00:00"));
        keep.favorite = true;

        let reject = sample_candidate("plain_02.txt", Some("txt"));

        let report = SelectionReport {
            total_scanned: 2,
            kept: 1,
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
                    candidate: keep,
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: Vec::new(),
                },
                EvaluatedPhoto {
                    candidate: reject,
                    decision: SelectionDecision::Reject(vec![
                        RejectionReason::UnsupportedExtension,
                        RejectionReason::EmptyFile,
                    ]),
                    overridden_rejection_reasons: Vec::new(),
                },
            ],
        };

        let csv = render_selection_csv(&report);
        let expected = concat!(
            "file_name,path,decision,rejection_reasons,rating,label,focus_score,exif_datetime_original,favorite\n",
            "\"\"\"hero\"\"_01.cr3\",\"dir,1/\"\"hero\"\"_01.cr3\",Keep,,5,\"Top, \"\"Pick\"\"\nHero\",42.50,2026:05:01 12:00:00,true\n",
            "plain_02.txt,plain_02.txt,Reject,UnsupportedExtension;EmptyFile,,,,,false\n",
        );
        assert_eq!(csv, expected);
    }

    #[test]
    fn write_selection_csv_writes_file_returns_count_and_refuses_overwrite_or_missing_parent() {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zorya_photo_csv_export_{}_{}",
            std::process::id(),
            seq
        ));
        fs::create_dir_all(&dir).expect("create temp dir");

        let cand = sample_candidate("dir/frame_01.cr3", Some("cr3"));
        let report = SelectionReport {
            total_scanned: 1,
            kept: 1,
            rejected: 0,
            rejection_reason_counts: Default::default(),
            duplicate_group_count: 0,
            duplicate_groups: Vec::new(),
            burst_group_count: 0,
            burst_groups: Vec::new(),
            favorites: None,
            selection_xmp_write: None,
            items: vec![EvaluatedPhoto {
                candidate: cand,
                decision: SelectionDecision::Keep,
                overridden_rejection_reasons: Vec::new(),
            }],
        };

        let out_csv = dir.join("selection.csv");
        let rows = write_selection_csv(&report, &out_csv).expect("write csv");
        assert_eq!(rows, 1);
        assert_eq!(
            fs::read_to_string(&out_csv).expect("read written csv"),
            render_selection_csv(&report)
        );

        // Refuses to overwrite existing file and preserves its exact bytes.
        let sentinel = b"existing-csv-do-not-overwrite";
        let existing_csv = dir.join("existing.csv");
        fs::write(&existing_csv, sentinel).expect("write existing csv");
        let err = write_selection_csv(&report, &existing_csv).expect_err("must refuse overwrite");
        assert!(matches!(err, CsvExportError::TargetAlreadyExists(p) if p == existing_csv));
        assert_eq!(fs::read(&existing_csv).expect("read existing"), sentinel);

        // Missing parent directory returns structured error.
        let missing_parent = dir.join("no_such_dir").join("out.csv");
        let missing_err =
            write_selection_csv(&report, &missing_parent).expect_err("must fail on missing parent");
        assert!(matches!(
            missing_err,
            CsvExportError::MissingParentDirectory(_)
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
