use crate::model::SelectionReport;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static PICKS_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

// PT-BR: Erros retornados ao gravar a lista de caminhos mantidos (picks) em disco com segurança.
// EN-GB: Errors returned when safely writing a kept-paths picks list to disk.
// AI-CTX: Mirrors CsvExportError so non-destructive export guards stay consistent across outputs.
#[derive(Debug)]
pub enum PicksExportError {
    InvalidOutputPath(PathBuf),
    MissingParentDirectory(PathBuf),
    TargetAlreadyExists(PathBuf),
    UnsafePathCharacter(PathBuf),
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl fmt::Display for PicksExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOutputPath(path) => {
                write!(f, "invalid picks list output path: {}", path.display())
            }
            Self::MissingParentDirectory(path) => {
                write!(
                    f,
                    "parent directory does not exist for picks list output: {}",
                    path.display()
                )
            }
            Self::TargetAlreadyExists(path) => {
                write!(
                    f,
                    "picks list file already exists (refusing to overwrite): {}",
                    path.display()
                )
            }
            Self::UnsafePathCharacter(path) => {
                write!(
                    f,
                    "refusing to export kept path containing newline or NUL control character: {}",
                    path.display()
                )
            }
            Self::Io { path, source } => {
                write!(
                    f,
                    "I/O error writing picks list {}: {source}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for PicksExportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::InvalidOutputPath(_)
            | Self::MissingParentDirectory(_)
            | Self::TargetAlreadyExists(_)
            | Self::UnsafePathCharacter(_) => None,
        }
    }
}

// PT-BR: Renderiza apenas os caminhos mantidos (`Keep`) na ordem final do relatório, um por linha (LF).
// EN-GB: Renders only kept (`Keep`) candidate paths in final report order, one per line (LF).
// AI-CTX: Plain-text output is directly reusable as --favorites input and in shell pipelines.
pub fn render_picks_list(report: &SelectionReport) -> String {
    let mut out = String::new();
    for item in &report.items {
        if item.decision.is_keep() {
            out.push_str(&item.candidate.path.display().to_string());
            out.push('\n');
        }
    }
    out
}

// PT-BR: Renderiza os caminhos mantidos (`Keep`) recusando caracteres de controle (\n, \r, \0) que injetam linhas.
// EN-GB: Renders kept (`Keep`) paths while rejecting control characters (\n, \r, \0) that would inject lines.
pub fn try_render_picks_list(report: &SelectionReport) -> Result<String, PicksExportError> {
    let mut out = String::new();
    for item in &report.items {
        if item.decision.is_keep() {
            let rendered = item.candidate.path.display().to_string();
            if rendered.contains(['\n', '\r', '\0']) {
                return Err(PicksExportError::UnsafePathCharacter(
                    item.candidate.path.clone(),
                ));
            }
            out.push_str(&rendered);
            out.push('\n');
        }
    }
    Ok(out)
}

// PT-BR: Grava a lista de picks de forma atômica, exigindo diretório pai existente e recusando sobrescrita (inclusive symlink pendente).
// EN-GB: Atomically writes the picks list, requiring an existing parent directory and refusing to overwrite (including dangling symlinks).
// AI-CTX: Uses create_new(true) temp file + sync_all + atomic hard_link commit; cleans up temp file on error.
pub fn write_picks_list(
    report: &SelectionReport,
    output_path: &Path,
) -> Result<usize, PicksExportError> {
    let file_name = output_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| PicksExportError::InvalidOutputPath(output_path.to_path_buf()))?;

    let parent = match output_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };

    if !parent.is_dir() {
        return Err(PicksExportError::MissingParentDirectory(
            parent.to_path_buf(),
        ));
    }

    if output_path.symlink_metadata().is_ok() {
        return Err(PicksExportError::TargetAlreadyExists(
            output_path.to_path_buf(),
        ));
    }

    let content = try_render_picks_list(report)?;
    let kept_count = report.items.iter().filter(|i| i.decision.is_keep()).count();
    let seq = PICKS_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!("{file_name}.tmp.{}.{seq}", std::process::id()));

    let result = (|| -> Result<(), PicksExportError> {
        let mut tmp_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|source| PicksExportError::Io {
                path: tmp_path.clone(),
                source,
            })?;

        tmp_file
            .write_all(content.as_bytes())
            .map_err(|source| PicksExportError::Io {
                path: tmp_path.clone(),
                source,
            })?;
        tmp_file.flush().map_err(|source| PicksExportError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        tmp_file.sync_all().map_err(|source| PicksExportError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        drop(tmp_file);

        // Atomic non-overwriting commit: hard_link fails with AlreadyExists even for dangling symlinks.
        match fs::hard_link(&tmp_path, output_path) {
            Ok(()) => {
                let _ = fs::remove_file(&tmp_path);
                Ok(())
            }
            Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => Err(
                PicksExportError::TargetAlreadyExists(output_path.to_path_buf()),
            ),
            Err(source) if source.kind() == std::io::ErrorKind::Unsupported => {
                if output_path.symlink_metadata().is_ok() {
                    return Err(PicksExportError::TargetAlreadyExists(
                        output_path.to_path_buf(),
                    ));
                }
                fs::rename(&tmp_path, output_path).map_err(|source| PicksExportError::Io {
                    path: output_path.to_path_buf(),
                    source,
                })
            }
            Err(source) => Err(PicksExportError::Io {
                path: output_path.to_path_buf(),
                source,
            }),
        }
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }

    result.map(|()| kept_count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        normalize_extension, EvaluatedPhoto, PhotoCandidate, RejectionReason, SelectionDecision,
    };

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
    fn renders_only_kept_paths_in_report_order_and_empty_when_none_kept() {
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
                    candidate: sample_candidate("photos/zeta.cr3", Some("cr3")),
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: Vec::new(),
                },
                EvaluatedPhoto {
                    candidate: sample_candidate("photos/bad.txt", Some("txt")),
                    decision: SelectionDecision::Reject(vec![
                        RejectionReason::UnsupportedExtension,
                    ]),
                    overridden_rejection_reasons: Vec::new(),
                },
                EvaluatedPhoto {
                    candidate: sample_candidate("photos/alpha.dng", Some("dng")),
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: Vec::new(),
                },
            ],
        };

        assert_eq!(
            render_picks_list(&report),
            "photos/zeta.cr3\nphotos/alpha.dng\n"
        );

        let empty_report = SelectionReport {
            total_scanned: 1,
            kept: 0,
            rejected: 1,
            rejection_reason_counts: Default::default(),
            duplicate_group_count: 0,
            duplicate_groups: Vec::new(),
            burst_group_count: 0,
            burst_groups: Vec::new(),
            favorites: None,
            selection_xmp_write: None,
            items: vec![EvaluatedPhoto {
                candidate: sample_candidate("photos/bad.txt", Some("txt")),
                decision: SelectionDecision::Reject(vec![RejectionReason::UnsupportedExtension]),
                overridden_rejection_reasons: Vec::new(),
            }],
        };

        assert_eq!(render_picks_list(&empty_report), "");
    }

    #[test]
    fn write_picks_list_writes_file_and_refuses_overwrite_or_missing_parent() {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zorya_photo_picks_export_{}_{}",
            std::process::id(),
            seq
        ));
        fs::create_dir_all(&dir).expect("create temp dir");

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
                    candidate: sample_candidate("dir/frame_01.cr3", Some("cr3")),
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: Vec::new(),
                },
                EvaluatedPhoto {
                    candidate: sample_candidate("dir/note.txt", Some("txt")),
                    decision: SelectionDecision::Reject(vec![
                        RejectionReason::UnsupportedExtension,
                    ]),
                    overridden_rejection_reasons: Vec::new(),
                },
            ],
        };

        let out_picks = dir.join("picks.txt");
        let count = write_picks_list(&report, &out_picks).expect("write picks list");
        assert_eq!(count, 1);
        assert_eq!(
            fs::read_to_string(&out_picks).expect("read written picks list"),
            "dir/frame_01.cr3\n"
        );

        let sentinel = b"existing-picks-do-not-overwrite";
        let existing_picks = dir.join("existing.txt");
        fs::write(&existing_picks, sentinel).expect("write existing picks");
        let err = write_picks_list(&report, &existing_picks).expect_err("must refuse overwrite");
        assert!(matches!(err, PicksExportError::TargetAlreadyExists(p) if p == existing_picks));
        assert_eq!(fs::read(&existing_picks).expect("read existing"), sentinel);

        let missing_parent = dir.join("no_such_dir").join("picks.txt");
        let missing_err =
            write_picks_list(&report, &missing_parent).expect_err("must fail on missing parent");
        assert!(matches!(
            missing_err,
            PicksExportError::MissingParentDirectory(_)
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn try_render_and_write_reject_control_characters_in_kept_paths_only() {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zorya_photo_picks_ctrl_{}_{}",
            std::process::id(),
            seq
        ));
        fs::create_dir_all(&dir).expect("create temp dir");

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
                    candidate: sample_candidate("dir/good\ninjected.cr3", Some("cr3")),
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: Vec::new(),
                },
                EvaluatedPhoto {
                    candidate: sample_candidate("dir/bad\rname.txt", Some("txt")),
                    decision: SelectionDecision::Reject(vec![
                        RejectionReason::UnsupportedExtension,
                    ]),
                    overridden_rejection_reasons: Vec::new(),
                },
            ],
        };

        let err = try_render_picks_list(&report).expect_err("must reject newline in kept path");
        assert!(matches!(err, PicksExportError::UnsafePathCharacter(_)));

        let out_picks = dir.join("picks.txt");
        let write_err =
            write_picks_list(&report, &out_picks).expect_err("must refuse writing unsafe path");
        assert!(matches!(
            write_err,
            PicksExportError::UnsafePathCharacter(_)
        ));
        assert!(!out_picks.exists());

        // Control chars in a rejected path do not block export of clean kept paths.
        let safe_report = SelectionReport {
            items: vec![
                EvaluatedPhoto {
                    candidate: sample_candidate("dir/clean.cr3", Some("cr3")),
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: Vec::new(),
                },
                EvaluatedPhoto {
                    candidate: sample_candidate("dir/bad\ninjected.txt", Some("txt")),
                    decision: SelectionDecision::Reject(vec![
                        RejectionReason::UnsupportedExtension,
                    ]),
                    overridden_rejection_reasons: Vec::new(),
                },
            ],
            ..report
        };
        let count = write_picks_list(&safe_report, &out_picks).expect("write safe picks");
        assert_eq!(count, 1);
        assert_eq!(
            fs::read_to_string(&out_picks).expect("read safe picks"),
            "dir/clean.cr3\n"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn write_picks_list_refuses_dangling_symlink() {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zorya_photo_picks_symlink_{}_{}",
            std::process::id(),
            seq
        ));
        fs::create_dir_all(&dir).expect("create temp dir");

        let link_path = dir.join("dangling.txt");
        let missing_target = dir.join("does_not_exist.txt");
        std::os::unix::fs::symlink(&missing_target, &link_path).expect("create dangling symlink");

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
                candidate: sample_candidate("dir/frame_01.cr3", Some("cr3")),
                decision: SelectionDecision::Keep,
                overridden_rejection_reasons: Vec::new(),
            }],
        };

        let err = write_picks_list(&report, &link_path).expect_err("must refuse dangling symlink");
        assert!(matches!(err, PicksExportError::TargetAlreadyExists(p) if p == link_path));
        assert!(!missing_target.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
