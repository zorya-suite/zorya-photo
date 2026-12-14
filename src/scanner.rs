use crate::focus::{compute_region_focus_score, decode_jpeg_to_luma};
use crate::model::{normalize_extension, PhotoCandidate};
use crate::raw_meta::{
    extract_raw_metadata_from_file, extract_sidecar_xmp_for_raw, is_raw_extension,
    parse_mwg_face_regions,
};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Errors produced when scanning a filesystem directory for candidate photos.
#[derive(Debug, Error)]
pub enum ScanError {
    #[error("target path does not exist: {0}")]
    PathNotFound(PathBuf),

    #[error("target path is not a directory: {0}")]
    NotADirectory(PathBuf),

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Traverses `root` safely using filesystem metadata only and returns candidates sorted by path.
pub fn scan_directory(root: &Path, recursive: bool) -> Result<Vec<PhotoCandidate>, ScanError> {
    let metadata = fs::metadata(root).map_err(|source| {
        if source.kind() == ErrorKind::NotFound {
            ScanError::PathNotFound(root.to_path_buf())
        } else {
            ScanError::Io {
                path: root.to_path_buf(),
                source,
            }
        }
    })?;

    if !metadata.is_dir() {
        return Err(ScanError::NotADirectory(root.to_path_buf()));
    }

    let mut candidates = Vec::new();
    collect_entries(root, recursive, &mut candidates)?;
    candidates.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(candidates)
}

fn collect_entries(
    dir: &Path,
    recursive: bool,
    candidates: &mut Vec<PhotoCandidate>,
) -> Result<(), ScanError> {
    let entries = fs::read_dir(dir).map_err(|source| ScanError::Io {
        path: dir.to_path_buf(),
        source,
    })?;

    for entry_result in entries {
        let entry = entry_result.map_err(|source| ScanError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|source| ScanError::Io {
            path: path.clone(),
            source,
        })?;

        if file_type.is_dir() {
            if recursive {
                collect_entries(&path, recursive, candidates)?;
            }
        } else if file_type.is_file() {
            let metadata = entry.metadata().map_err(|source| ScanError::Io {
                path: path.clone(),
                source,
            })?;
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let extension = path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(normalize_extension);

            let byte_size = metadata.len();
            let is_non_empty_raw =
                byte_size > 0 && extension.as_deref().is_some_and(is_raw_extension);

            let (
                embedded_preview,
                preview_hash,
                focus_score,
                exif_datetime_original,
                embedded_xmp,
                xmp_summary,
                preview_bytes,
                unreadable,
            ) = if is_non_empty_raw {
                match extract_raw_metadata_from_file(&path) {
                    Ok(raw) => (
                        raw.jpeg_preview.as_ref().map(|p| p.summary()),
                        raw.preview_hash,
                        raw.focus_score,
                        raw.exif_datetime_original,
                        raw.xmp,
                        raw.xmp_summary,
                        raw.jpeg_preview.map(|p| p.bytes),
                        false,
                    ),
                    Err(_) => (None, None, None, None, None, None, None, true),
                }
            } else {
                (None, None, None, None, None, None, None, false)
            };

            let (sidecar_xmp, sidecar_xmp_summary) = if is_non_empty_raw {
                let sidecar = extract_sidecar_xmp_for_raw(&path);
                (sidecar.xmp, sidecar.summary)
            } else {
                (None, None)
            };

            let effective_xmp = sidecar_xmp.as_deref().or(embedded_xmp.as_deref());
            let parsed_regions = effective_xmp
                .map(parse_mwg_face_regions)
                .unwrap_or_default();
            let face_regions = if parsed_regions.is_empty() {
                None
            } else {
                Some(parsed_regions)
            };

            let face_focus_scores = match (face_regions.as_deref(), preview_bytes.as_deref()) {
                (Some(regions), Some(jpeg)) => {
                    if let Some((luma, w, h)) = decode_jpeg_to_luma(jpeg) {
                        let scores: Vec<_> = regions
                            .iter()
                            .filter_map(|region| compute_region_focus_score(&luma, w, h, region))
                            .collect();
                        if scores.is_empty() {
                            None
                        } else {
                            Some(scores)
                        }
                    } else {
                        None
                    }
                }
                _ => None,
            };

            candidates.push(PhotoCandidate {
                path,
                file_name,
                extension,
                byte_size,
                favorite: false,
                unreadable,
                embedded_preview,
                preview_hash,
                focus_score,
                exif_datetime_original,
                face_regions,
                face_focus_scores,
                embedded_xmp,
                xmp_summary,
                sidecar_xmp,
                sidecar_xmp_summary,
            });
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "zorya_photo_scanner_test_{}_{}_{}",
                prefix,
                std::process::id(),
                id
            ));
            fs::create_dir_all(&path).expect("create temp test dir");
            Self { path }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn empty_directory_returns_empty_vec_without_error() {
        let temp = TempDirGuard::new("empty");
        let result = scan_directory(&temp.path, false).expect("empty dir should scan cleanly");
        assert!(result.is_empty());
    }

    #[test]
    fn missing_directory_returns_path_not_found() {
        let missing = std::env::temp_dir().join(format!(
            "zorya_photo_missing_dir_{}_{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let err = scan_directory(&missing, false).expect_err("missing dir should fail");
        assert!(matches!(err, ScanError::PathNotFound(p) if p == missing));
    }

    #[test]
    fn file_path_returns_not_a_directory() {
        let temp = TempDirGuard::new("not_dir");
        let file_path = temp.path.join("sample_shot.jpg");
        fs::write(&file_path, b"synthetic").expect("write temp file");

        let err = scan_directory(&file_path, false).expect_err("file path should fail");
        assert!(matches!(err, ScanError::NotADirectory(p) if p == file_path));
    }

    #[test]
    fn scans_files_deterministically_with_optional_recursion() {
        let temp = TempDirGuard::new("recursive");
        let nested = temp.path.join("sub_batch");
        fs::create_dir_all(&nested).expect("create nested dir");

        fs::write(temp.path.join("b_shot.CR3"), b"12345").expect("write b_shot.CR3");
        fs::write(temp.path.join("a_shot.jpg"), b"123").expect("write a_shot.jpg");
        fs::write(nested.join("c_shot.dng"), b"1234567").expect("write c_shot.dng");

        let non_recursive = scan_directory(&temp.path, false).expect("non-recursive scan");
        let non_rec_names: Vec<&str> = non_recursive.iter().map(|c| c.file_name.as_str()).collect();
        assert_eq!(non_rec_names, vec!["a_shot.jpg", "b_shot.CR3"]);
        assert_eq!(non_recursive[1].extension.as_deref(), Some("cr3"));
        assert_eq!(non_recursive[1].byte_size, 5);

        let recursive = scan_directory(&temp.path, true).expect("recursive scan");
        let rec_names: Vec<&str> = recursive.iter().map(|c| c.file_name.as_str()).collect();
        assert_eq!(rec_names, vec!["a_shot.jpg", "b_shot.CR3", "c_shot.dng"]);
    }
}
