use crate::model::{
    normalize_extension, BurstGroup, DuplicateGroup, EvaluatedPhoto, FavoritesSummary,
    PhotoCandidate, RejectionReason, SelectionCriteria, SelectionDecision, SelectionReport,
    DEFAULT_ALLOWED_EXTENSIONS,
};
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// Evaluates a single `PhotoCandidate` deterministically against `SelectionCriteria`.
#[must_use]
pub fn evaluate_candidate(
    candidate: &PhotoCandidate,
    criteria: &SelectionCriteria,
) -> EvaluatedPhoto {
    let mut reasons = Vec::new();

    if candidate.unreadable {
        reasons.push(RejectionReason::UnreadableFile);
    }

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

    if !matches_min_focus_score(candidate, criteria) {
        reasons.push(RejectionReason::BelowMinFocusScore);
    }

    let decision = if reasons.is_empty() {
        SelectionDecision::Keep
    } else {
        SelectionDecision::Reject(reasons)
    };

    EvaluatedPhoto {
        candidate: candidate.clone(),
        decision,
        overridden_rejection_reasons: Vec::new(),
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

// PT-BR: Avalia o limiar opcional de pontuação de foco (`min_focus_score`) de forma inclusiva.
// EN-GB: Evaluates the optional focus score threshold (`min_focus_score`) inclusively.
// AI-CTX: Returns true when threshold is None (preserving v0.1 default); non-finite thresholds fail closed.
fn matches_min_focus_score(candidate: &PhotoCandidate, criteria: &SelectionCriteria) -> bool {
    let Some(threshold) = criteria.min_focus_score else {
        return true;
    };

    if !threshold.is_finite() {
        return false;
    }

    candidate
        .focus_score
        .is_some_and(|focus| focus.score >= threshold)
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

/// Maximum consecutive EXIF capture gap (in seconds) chained into the same burst group.
pub const BURST_TIMESTAMP_MAX_GAP_SECS: i64 = 2;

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

/// Parses an EXIF timestamp (`"YYYY:MM:DD HH:MM:SS"`) into deterministic epoch seconds.
fn parse_exif_datetime_to_unix_secs(ts: &str) -> Option<i64> {
    let trimmed = ts.trim();
    if trimmed.len() < 19 {
        return None;
    }
    let date_part = trimmed.get(0..10)?;
    let sep = trimmed.as_bytes().get(10).copied()?;
    if sep != b' ' && sep != b'T' {
        return None;
    }
    let time_part = trimmed.get(11..19)?;

    let date_sep1 = date_part.as_bytes().get(4).copied()?;
    let date_sep2 = date_part.as_bytes().get(7).copied()?;
    if !((date_sep1 == b':' && date_sep2 == b':') || (date_sep1 == b'-' && date_sep2 == b'-')) {
        return None;
    }
    if time_part.as_bytes().get(2).copied()? != b':'
        || time_part.as_bytes().get(5).copied()? != b':'
    {
        return None;
    }

    let year = date_part.get(0..4)?.parse::<i64>().ok()?;
    let month = date_part.get(5..7)?.parse::<u32>().ok()?;
    let day = date_part.get(8..10)?.parse::<u32>().ok()?;
    let hour = time_part.get(0..2)?.parse::<i64>().ok()?;
    let minute = time_part.get(3..5)?.parse::<i64>().ok()?;
    let second = time_part.get(6..8)?.parse::<i64>().ok()?;

    if year < 1970
        || !(1..=12).contains(&month)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
    {
        return None;
    }
    let max_day = days_in_month(year, month);
    if day == 0 || day > max_day {
        return None;
    }

    let days = days_from_civil(year, month, day);
    days.checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Howard Hinnant's civil-from-days formula returning days since 1970-01-01.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let m = i64::from(m);
    let d = i64::from(d);
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Groups photo candidates in the same parent directory into bursts (`>= 2` members):
///
/// 1. **EXIF timestamp proximity (preferred):** candidates with valid `exif_datetime_original`
///    are sorted by capture time and chained when consecutive timestamps differ by
///    `<= BURST_TIMESTAMP_MAX_GAP_SECS` (2 seconds), regardless of filename prefix.
/// 2. **Filename-sequence fallback:** candidates without a valid EXIF timestamp fall back to
///    grouping by shared non-numeric stem prefix + trailing numeric sequence (`IMG_1201`,
///    `IMG_1202`).
///
/// Only candidates with recognized photo extensions (`DEFAULT_ALLOWED_EXTENSIONS`) are
/// considered. Report-only; does not alter `Keep`/`Reject` decisions.
#[must_use]
pub fn detect_burst_groups(candidates: &[PhotoCandidate]) -> Vec<BurstGroup> {
    let mut by_dir: BTreeMap<PathBuf, Vec<&PhotoCandidate>> = BTreeMap::new();

    for candidate in candidates {
        let is_photo = candidate.extension.as_deref().is_some_and(|ext| {
            DEFAULT_ALLOWED_EXTENSIONS.contains(&normalize_extension(ext).as_str())
        });
        if !is_photo {
            continue;
        }
        let directory = candidate
            .path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        by_dir.entry(directory).or_default().push(candidate);
    }

    let mut groups = Vec::new();

    for (directory, dir_candidates) in by_dir {
        let mut timestamped: Vec<(i64, &str, &PhotoCandidate)> = Vec::new();
        let mut untimestamped: Vec<&PhotoCandidate> = Vec::new();

        for cand in dir_candidates {
            if let Some(raw_ts) = cand.exif_datetime_original.as_deref() {
                if let Some(secs) = parse_exif_datetime_to_unix_secs(raw_ts) {
                    timestamped.push((secs, raw_ts, cand));
                    continue;
                }
            }
            untimestamped.push(cand);
        }

        // 1. Timestamp proximity chaining (<= BURST_TIMESTAMP_MAX_GAP_SECS).
        timestamped.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.path.cmp(&b.2.path)));
        let mut chain: Vec<(i64, &str, &PhotoCandidate)> = Vec::new();
        for item in timestamped {
            if let Some(prev) = chain.last() {
                if item.0 - prev.0 <= BURST_TIMESTAMP_MAX_GAP_SECS {
                    chain.push(item);
                } else {
                    flush_timestamp_chain(&directory, &chain, &mut groups);
                    chain.clear();
                    chain.push(item);
                }
            } else {
                chain.push(item);
            }
        }
        flush_timestamp_chain(&directory, &chain, &mut groups);

        // 2. Filename-sequence fallback for candidates without EXIF timestamps.
        let mut by_prefix: BTreeMap<String, Vec<(u64, PathBuf)>> = BTreeMap::new();
        for cand in untimestamped {
            let Some(stem) = cand.path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some((prefix, number)) = split_burst_stem(stem) else {
                continue;
            };
            by_prefix
                .entry(prefix.to_string())
                .or_default()
                .push((number, cand.path.clone()));
        }
        for (prefix, mut members) in by_prefix {
            if members.len() < 2 {
                continue;
            }
            members.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            let numbers = members.iter().map(|(n, _)| *n).collect();
            let paths = members.into_iter().map(|(_, p)| p).collect();
            groups.push(BurstGroup {
                directory: directory.clone(),
                prefix,
                start_timestamp: None,
                end_timestamp: None,
                numbers,
                paths,
            });
        }
    }

    groups.sort_by(|a, b| {
        a.directory
            .cmp(&b.directory)
            .then_with(|| a.start_timestamp.cmp(&b.start_timestamp))
            .then_with(|| a.prefix.cmp(&b.prefix))
            .then_with(|| a.paths.cmp(&b.paths))
    });

    groups
}

fn flush_timestamp_chain(
    directory: &Path,
    chain: &[(i64, &str, &PhotoCandidate)],
    groups: &mut Vec<BurstGroup>,
) {
    if chain.len() < 2 {
        return;
    }

    let start_timestamp = chain.first().map(|(_, ts, _)| (*ts).to_string());
    let end_timestamp = chain.last().map(|(_, ts, _)| (*ts).to_string());

    let parsed_stems: Vec<Option<(&str, u64)>> = chain
        .iter()
        .map(|(_, _, c)| {
            c.path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(split_burst_stem)
        })
        .collect();

    let first_prefix = parsed_stems.first().and_then(|opt| opt.map(|(p, _)| p));
    let shared_prefix = first_prefix.filter(|first| {
        parsed_stems
            .iter()
            .all(|opt| opt.is_some_and(|(p, _)| p == *first))
    });

    let prefix = shared_prefix.unwrap_or("exif-timestamp").to_string();
    let numbers = if shared_prefix.is_some() {
        parsed_stems
            .iter()
            .filter_map(|opt| opt.map(|(_, n)| n))
            .collect()
    } else {
        Vec::new()
    };
    let paths = chain.iter().map(|(_, _, c)| c.path.clone()).collect();

    groups.push(BurstGroup {
        directory: directory.to_path_buf(),
        prefix,
        start_timestamp,
        end_timestamp,
        numbers,
        paths,
    });
}

// PT-BR: Agrega deterministicamente a contagem de cada motivo de rejeição entre os itens avaliados.
// EN-GB: Deterministically aggregates the count of each rejection reason across evaluated items.
// AI-CTX: Uses BTreeMap keyed by RejectionReason::code() for stable alphabetical ordering in JSON and CLI output.
#[must_use]
pub fn count_rejection_reasons(items: &[EvaluatedPhoto]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for item in items {
        if let SelectionDecision::Reject(reasons) = &item.decision {
            for reason in reasons {
                *counts.entry(reason.code().to_string()).or_insert(0) += 1;
            }
        }
    }
    counts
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
    let rejection_reason_counts = count_rejection_reasons(&items);
    let duplicate_groups = detect_duplicate_groups(candidates);
    let duplicate_group_count = duplicate_groups.len();
    let burst_groups = detect_burst_groups(candidates);
    let burst_group_count = burst_groups.len();

    SelectionReport {
        total_scanned,
        kept,
        rejected,
        rejection_reason_counts,
        duplicate_group_count,
        duplicate_groups,
        burst_group_count,
        burst_groups,
        favorites: None,
        selection_xmp_write: None,
        items,
    }
}

/// Errors produced when loading a favorites list from disk.
#[derive(Debug)]
pub enum FavoritesError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl fmt::Display for FavoritesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(
                    f,
                    "failed to read favorites file {}: {source}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for FavoritesError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
        }
    }
}

/// Loads a UTF-8 favorites file in read-only mode and parses its entries with [`parse_favorites`].
pub fn load_favorites_file(path: &Path) -> Result<Vec<String>, FavoritesError> {
    let text = fs::read_to_string(path).map_err(|source| FavoritesError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(parse_favorites(&text))
}

/// Parses a UTF-8 favorites text into deduplicated entries (preserving first-seen order).
///
/// Rules:
/// - Ignores blank lines and lines starting with `#` (after trimming leading/trailing whitespace).
/// - If a line contains a comma, extracts only the first CSV field (supporting RFC 4180
///   quoted first fields with doubled `""` quotes) so selection CSV exports can be reused.
/// - Trims surrounding whitespace and surrounding `"` quotes, ignores empty results, and
///   deduplicates exact entries.
#[must_use]
pub fn parse_favorites(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut entries = Vec::new();

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        let first_field = extract_csv_first_field(trimmed);
        let cleaned = strip_surrounding_quotes(first_field.trim()).trim();
        if cleaned.is_empty() {
            continue;
        }

        if seen.insert(cleaned.to_string()) {
            entries.push(cleaned.to_string());
        }
    }

    entries
}

fn extract_csv_first_field(line: &str) -> String {
    if let Some(after_open) = line.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = after_open.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    out.push('"');
                } else {
                    return out;
                }
            } else {
                out.push(ch);
            }
        }
        return out;
    }

    match line.split_once(',') {
        Some((first, _)) => first.to_string(),
        None => line.to_string(),
    }
}

fn strip_surrounding_quotes(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(s)
}

/// Applies imported favorite entries to an already-evaluated [`SelectionReport`].
///
/// Behavior:
/// - A candidate matches when any entry equals its `file_name` OR its full `path` string.
/// - Matched candidates receive `candidate.favorite = true`.
/// - Selection-rule rejects (`UnsupportedExtension`, `EmptyFile`, `BelowMinSize`, `AboveMaxSize`,
///   `XmpFilterMismatch`, `BelowMinFocusScore`) are forced to [`SelectionDecision::Keep`] while preserving their
///   original rejection reasons in `EvaluatedPhoto::overridden_rejection_reasons` and updating
///   `report.kept` / `report.rejected`.
/// - Candidates whose RAW file could not be read (`candidate.unreadable` or
///   [`RejectionReason::UnreadableFile`]) stay `Reject` — favorites only override selection-rule
///   rejects.
#[must_use]
pub fn apply_favorites(report: &mut SelectionReport, entries: &[String]) -> FavoritesSummary {
    let entry_set: HashSet<&str> = entries.iter().map(String::as_str).collect();
    let mut matched_entries: HashSet<String> = HashSet::new();
    let mut favorites_matched = 0usize;

    for item in &mut report.items {
        let path_str = item.candidate.path.display().to_string();
        let name_hit = entry_set.contains(item.candidate.file_name.as_str());
        let path_hit = entry_set.contains(path_str.as_str());

        if !name_hit && !path_hit {
            continue;
        }

        if name_hit {
            matched_entries.insert(item.candidate.file_name.clone());
        }
        if path_hit {
            matched_entries.insert(path_str);
        }

        favorites_matched += 1;
        item.candidate.favorite = true;

        if let SelectionDecision::Reject(reasons) = &item.decision {
            let is_unreadable =
                item.candidate.unreadable || reasons.contains(&RejectionReason::UnreadableFile);
            if !is_unreadable {
                item.overridden_rejection_reasons = reasons.clone();
                item.decision = SelectionDecision::Keep;
                report.kept += 1;
                report.rejected = report.rejected.saturating_sub(1);
            }
        }
    }

    // PT-BR: Recalcula as contagens de rejeição após os overrides de favoritos.
    // EN-GB: Recomputes rejection reason counts after favorite overrides are applied.
    // AI-CTX: Keeps report.rejection_reason_counts consistent with updated item decisions and kept/rejected totals.
    report.rejection_reason_counts = count_rejection_reasons(&report.items);

    let favorites_entries = entries.len();
    let favorites_unmatched = favorites_entries.saturating_sub(matched_entries.len());
    let summary = FavoritesSummary {
        favorites_entries,
        favorites_matched,
        favorites_unmatched,
    };
    report.favorites = Some(summary.clone());
    summary
}

/// Deterministic report sorting modes applied after evaluation, favorites, and grouping.
///
/// [`BurstGroup`] and [`DuplicateGroup`] contents remain as computed prior to sorting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortMode {
    #[default]
    None,
    Name,
    Focus,
    Rating,
    Datetime,
    FavoritesFirst,
}

/// Sorts `report.items` deterministically according to `mode`, using ascending `path`
/// as the final tie-breaker (except [`SortMode::None`], which preserves existing order).
///
/// Does not modify selection decisions, counts, [`BurstGroup`]s, or [`DuplicateGroup`]s.
pub fn apply_sort(report: &mut SelectionReport, mode: SortMode) {
    use std::cmp::Ordering;

    if mode == SortMode::None {
        return;
    }

    report.items.sort_by(|a, b| {
        let primary = match mode {
            SortMode::None => Ordering::Equal,
            SortMode::Name => a.candidate.file_name.cmp(&b.candidate.file_name),
            SortMode::Focus => match (a.candidate.focus_score, b.candidate.focus_score) {
                (Some(fa), Some(fb)) => fb.score.total_cmp(&fa.score),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
            SortMode::Rating => {
                let ra = a.candidate.effective_xmp_summary().and_then(|s| s.rating);
                let rb = b.candidate.effective_xmp_summary().and_then(|s| s.rating);
                match (ra, rb) {
                    (Some(va), Some(vb)) => vb.cmp(&va),
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => Ordering::Equal,
                }
            }
            SortMode::Datetime => match (
                a.candidate.exif_datetime_original.as_deref(),
                b.candidate.exif_datetime_original.as_deref(),
            ) {
                (Some(da), Some(db)) => da.cmp(db),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
            SortMode::FavoritesFirst => b
                .candidate
                .favorite
                .cmp(&a.candidate.favorite)
                .then_with(|| a.candidate.file_name.cmp(&b.candidate.file_name)),
        };

        primary.then_with(|| a.candidate.path.cmp(&b.candidate.path))
    });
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

    #[test]
    fn groups_bursts_by_exif_timestamp_proximity_with_gap_split_and_filename_fallback() {
        let mut a1 = make_candidate("dir_a/alpha.cr3", Some("cr3"), 1024);
        a1.exif_datetime_original = Some("2026:05:01 12:00:00".to_string());

        // Different filename prefix, 1s later -> grouped into same burst.
        let mut a2 = make_candidate("dir_a/zeta.dng", Some("dng"), 1024);
        a2.exif_datetime_original = Some("2026:05:01 12:00:01".to_string());

        // 10s gap -> splits from [alpha, zeta]; pairs with delta (2s gap).
        let mut a3 = make_candidate("dir_a/gamma.tiff", Some("tiff"), 1024);
        a3.exif_datetime_original = Some("2026:05:01 12:00:11".to_string());

        let mut a4 = make_candidate("dir_a/delta.jpg", Some("jpg"), 1024);
        a4.exif_datetime_original = Some("2026:05:01 12:00:13".to_string());

        // Untimestamped candidates in dir_b -> fall back to filename-sequence grouping.
        let b1 = make_candidate("dir_b/IMG_1201.cr3", Some("cr3"), 1024);
        let b2 = make_candidate("dir_b/IMG_1202.cr3", Some("cr3"), 1024);

        let report = evaluate_candidates(&[a4, b2, a1, a3, b1, a2], &SelectionCriteria::default());

        assert_eq!(report.total_scanned, 6);
        assert_eq!(report.kept, 6);
        assert_eq!(report.rejected, 0);

        assert_eq!(report.burst_group_count, 3);

        assert_eq!(report.burst_groups[0].directory, PathBuf::from("dir_a"));
        assert_eq!(
            report.burst_groups[0].start_timestamp.as_deref(),
            Some("2026:05:01 12:00:00")
        );
        assert_eq!(
            report.burst_groups[0].end_timestamp.as_deref(),
            Some("2026:05:01 12:00:01")
        );
        assert_eq!(
            report.burst_groups[0].paths,
            vec![
                PathBuf::from("dir_a/alpha.cr3"),
                PathBuf::from("dir_a/zeta.dng"),
            ]
        );

        assert_eq!(report.burst_groups[1].directory, PathBuf::from("dir_a"));
        assert_eq!(
            report.burst_groups[1].start_timestamp.as_deref(),
            Some("2026:05:01 12:00:11")
        );
        assert_eq!(
            report.burst_groups[1].end_timestamp.as_deref(),
            Some("2026:05:01 12:00:13")
        );
        assert_eq!(
            report.burst_groups[1].paths,
            vec![
                PathBuf::from("dir_a/gamma.tiff"),
                PathBuf::from("dir_a/delta.jpg"),
            ]
        );

        assert_eq!(report.burst_groups[2].directory, PathBuf::from("dir_b"));
        assert_eq!(report.burst_groups[2].prefix, "IMG_");
        assert_eq!(report.burst_groups[2].start_timestamp, None);
        assert_eq!(report.burst_groups[2].end_timestamp, None);
        assert_eq!(
            report.burst_groups[2].paths,
            vec![
                PathBuf::from("dir_b/IMG_1201.cr3"),
                PathBuf::from("dir_b/IMG_1202.cr3"),
            ]
        );
    }

    #[test]
    fn parse_favorites_ignores_blanks_comments_quotes_csv_tail_and_dupes() {
        let input = "\n   \n# comment line\n  # indented comment\nIMG_0001.CR3\n\"IMG_0001.CR3\"\n  \"dir,1/shot_02.dng\",Keep,extra\nplain_03.cr3,Reject,EmptyFile\n\"\"\n   \n";
        let parsed = parse_favorites(input);
        assert_eq!(
            parsed,
            vec![
                String::from("IMG_0001.CR3"),
                String::from("dir,1/shot_02.dng"),
                String::from("plain_03.cr3"),
            ]
        );
    }

    #[test]
    fn apply_favorites_overrides_selection_rejects_preserves_reasons_counts_unmatched_and_keeps_unreadable_rejected(
    ) {
        let mut keep_fav = make_candidate("keep_01.cr3", Some("cr3"), 1024);
        keep_fav.path = PathBuf::from("dir/keep_01.cr3");

        let mut reject_fav = make_candidate("reject_02.txt", Some("txt"), 0);
        reject_fav.path = PathBuf::from("dir/reject_02.txt");

        let mut unreadable_fav = make_candidate("broken_03.cr3", Some("cr3"), 1024);
        unreadable_fav.path = PathBuf::from("dir/broken_03.cr3");
        unreadable_fav.unreadable = true;

        let mut other_reject = make_candidate("other_04.txt", Some("txt"), 512);
        other_reject.path = PathBuf::from("dir/other_04.txt");

        let mut report = evaluate_candidates(
            &[keep_fav, reject_fav, unreadable_fav, other_reject],
            &SelectionCriteria::default(),
        );
        assert_eq!(report.kept, 1);
        assert_eq!(report.rejected, 3);

        let entries = vec![
            String::from("keep_01.cr3"),       // matches by file_name
            String::from("dir/reject_02.txt"), // matches by full path
            String::from("broken_03.cr3"),     // matches unreadable -> stays Reject
            String::from("missing_999.cr3"),   // unmatched
        ];

        let summary = apply_favorites(&mut report, &entries);
        assert_eq!(
            summary,
            FavoritesSummary {
                favorites_entries: 4,
                favorites_matched: 3,
                favorites_unmatched: 1,
            }
        );
        assert_eq!(report.favorites.as_ref(), Some(&summary));
        assert_eq!(report.kept, 2);
        assert_eq!(report.rejected, 2);

        // 1. Already Keep -> favorite=true, Keep, no overridden reasons.
        assert!(report.items[0].candidate.favorite);
        assert_eq!(report.items[0].decision, SelectionDecision::Keep);
        assert!(report.items[0].overridden_rejection_reasons.is_empty());

        // 2. Selection-rule Reject -> forced to Keep, favorite=true, original reasons preserved.
        assert!(report.items[1].candidate.favorite);
        assert_eq!(report.items[1].decision, SelectionDecision::Keep);
        assert_eq!(
            report.items[1].overridden_rejection_reasons,
            vec![
                RejectionReason::UnsupportedExtension,
                RejectionReason::EmptyFile,
            ]
        );

        // 3. Unreadable RAW candidate -> stays Reject(UnreadableFile).
        assert!(report.items[2].candidate.favorite);
        assert_eq!(
            report.items[2].decision,
            SelectionDecision::Reject(vec![RejectionReason::UnreadableFile])
        );
        assert!(report.items[2].overridden_rejection_reasons.is_empty());

        // 4. Non-favorite -> untouched.
        assert!(!report.items[3].candidate.favorite);
        assert_eq!(
            report.items[3].decision,
            SelectionDecision::Reject(vec![RejectionReason::UnsupportedExtension])
        );
    }

    #[test]
    fn load_favorites_file_returns_typed_error_on_missing_file() {
        let missing = PathBuf::from("/tmp/zorya_photo_definitely_missing_favorites_12345.txt");
        let err = load_favorites_file(&missing).expect_err("missing favorites file must fail");
        assert!(matches!(err, FavoritesError::Io { path, .. } if path == missing));
    }

    #[test]
    fn apply_sort_orders_all_modes_deterministically_with_none_last_and_path_tiebreak() {
        use crate::focus::FocusScore;
        use crate::model::XmpSummary;

        let mut c1 = make_candidate("b_same.cr3", Some("cr3"), 1024);
        c1.path = PathBuf::from("dir_z/b_same.cr3");
        c1.focus_score = Some(FocusScore {
            score: 10.0,
            width: 10,
            height: 10,
        });
        c1.xmp_summary = Some(XmpSummary {
            rating: Some(3),
            ..XmpSummary::default()
        });
        c1.exif_datetime_original = Some(String::from("2026:05:01 12:00:05"));

        let mut c2 = make_candidate("a_first.cr3", Some("cr3"), 1024);
        c2.path = PathBuf::from("dir_m/a_first.cr3");
        c2.focus_score = Some(FocusScore {
            score: 99.5,
            width: 10,
            height: 10,
        });
        c2.xmp_summary = Some(XmpSummary {
            rating: Some(5),
            ..XmpSummary::default()
        });
        c2.exif_datetime_original = Some(String::from("2026:05:01 12:00:01"));
        c2.favorite = true;

        // Same file_name as c1 ("b_same.cr3"), earlier path ("dir_a/..."), all optional fields None.
        let mut c3 = make_candidate("b_same.cr3", Some("cr3"), 1024);
        c3.path = PathBuf::from("dir_a/b_same.cr3");
        c3.favorite = true;

        let mut c4 = make_candidate("c_mid.cr3", Some("cr3"), 1024);
        c4.path = PathBuf::from("dir_b/c_mid.cr3");
        c4.focus_score = Some(FocusScore {
            score: 10.0,
            width: 10,
            height: 10,
        });
        c4.xmp_summary = Some(XmpSummary {
            rating: Some(5),
            ..XmpSummary::default()
        });
        c4.exif_datetime_original = Some(String::from("2026:05:01 12:00:01"));

        let base = evaluate_candidates(&[c1, c2, c3, c4], &SelectionCriteria::default());

        let paths = |rep: &SelectionReport| -> Vec<String> {
            rep.items
                .iter()
                .map(|i| i.candidate.path.display().to_string())
                .collect()
        };

        // 1. None preserves input order.
        let mut r_none = base.clone();
        apply_sort(&mut r_none, SortMode::None);
        assert_eq!(
            paths(&r_none),
            vec![
                "dir_z/b_same.cr3",
                "dir_m/a_first.cr3",
                "dir_a/b_same.cr3",
                "dir_b/c_mid.cr3",
            ]
        );

        // 2. Name asc + path asc tie-break (dir_a/b_same.cr3 before dir_z/b_same.cr3).
        let mut r_name = base.clone();
        apply_sort(&mut r_name, SortMode::Name);
        assert_eq!(
            paths(&r_name),
            vec![
                "dir_m/a_first.cr3",
                "dir_a/b_same.cr3",
                "dir_z/b_same.cr3",
                "dir_b/c_mid.cr3",
            ]
        );

        // 3. Focus desc, tie-break path asc, None last.
        let mut r_focus = base.clone();
        apply_sort(&mut r_focus, SortMode::Focus);
        assert_eq!(
            paths(&r_focus),
            vec![
                "dir_m/a_first.cr3", // 99.5
                "dir_b/c_mid.cr3",   // 10.0, dir_b < dir_z
                "dir_z/b_same.cr3",  // 10.0
                "dir_a/b_same.cr3",  // None last
            ]
        );

        // 4. Rating desc, tie-break path asc, None last.
        let mut r_rating = base.clone();
        apply_sort(&mut r_rating, SortMode::Rating);
        assert_eq!(
            paths(&r_rating),
            vec![
                "dir_b/c_mid.cr3",   // 5, dir_b < dir_m
                "dir_m/a_first.cr3", // 5
                "dir_z/b_same.cr3",  // 3
                "dir_a/b_same.cr3",  // None last
            ]
        );

        // 5. Datetime asc, tie-break path asc, None last.
        let mut r_dt = base.clone();
        apply_sort(&mut r_dt, SortMode::Datetime);
        assert_eq!(
            paths(&r_dt),
            vec![
                "dir_b/c_mid.cr3",   // 12:00:01, dir_b < dir_m
                "dir_m/a_first.cr3", // 12:00:01
                "dir_z/b_same.cr3",  // 12:00:05
                "dir_a/b_same.cr3",  // None last
            ]
        );

        // 6. FavoritesFirst: favorites first sorted by name asc, then non-favorites by name asc.
        let mut r_fav = base;
        apply_sort(&mut r_fav, SortMode::FavoritesFirst);
        assert_eq!(
            paths(&r_fav),
            vec![
                "dir_m/a_first.cr3", // fav, a_first
                "dir_a/b_same.cr3",  // fav, b_same
                "dir_z/b_same.cr3",  // non-fav, b_same
                "dir_b/c_mid.cr3",   // non-fav, c_mid
            ]
        );
    }

    #[test]
    fn min_focus_score_none_preserves_keep_when_focus_score_missing() {
        let candidate = make_candidate("no_preview.dng", Some("dng"), 1024);
        let criteria = SelectionCriteria::default();
        assert_eq!(criteria.min_focus_score, None);
        assert_eq!(
            evaluate_candidate(&candidate, &criteria).decision,
            SelectionDecision::Keep
        );
    }

    #[test]
    fn min_focus_score_keeps_at_or_above_threshold_and_rejects_below_or_missing() {
        use crate::focus::FocusScore;

        let criteria = SelectionCriteria {
            min_focus_score: Some(25.0),
            ..SelectionCriteria::default()
        };

        let mut above = make_candidate("above.cr3", Some("cr3"), 1024);
        above.focus_score = Some(FocusScore {
            score: 40.5,
            width: 16,
            height: 16,
        });
        assert_eq!(
            evaluate_candidate(&above, &criteria).decision,
            SelectionDecision::Keep
        );

        let mut exact = make_candidate("exact.cr3", Some("cr3"), 1024);
        exact.focus_score = Some(FocusScore {
            score: 25.0,
            width: 16,
            height: 16,
        });
        assert_eq!(
            evaluate_candidate(&exact, &criteria).decision,
            SelectionDecision::Keep
        );

        let mut below = make_candidate("below.cr3", Some("cr3"), 1024);
        below.focus_score = Some(FocusScore {
            score: 24.99,
            width: 16,
            height: 16,
        });
        assert_eq!(
            evaluate_candidate(&below, &criteria).decision,
            SelectionDecision::Reject(vec![RejectionReason::BelowMinFocusScore])
        );

        let missing = make_candidate("missing.cr3", Some("cr3"), 1024);
        assert_eq!(
            evaluate_candidate(&missing, &criteria).decision,
            SelectionDecision::Reject(vec![RejectionReason::BelowMinFocusScore])
        );
    }

    #[test]
    fn min_focus_score_non_finite_threshold_rejects_defensively() {
        use crate::focus::FocusScore;

        let mut sharp = make_candidate("sharp.cr3", Some("cr3"), 1024);
        sharp.focus_score = Some(FocusScore {
            score: 500.0,
            width: 16,
            height: 16,
        });

        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let criteria = SelectionCriteria {
                min_focus_score: Some(bad),
                ..SelectionCriteria::default()
            };
            assert_eq!(
                evaluate_candidate(&sharp, &criteria).decision,
                SelectionDecision::Reject(vec![RejectionReason::BelowMinFocusScore])
            );
        }
    }

    #[test]
    fn apply_favorites_overrides_below_min_focus_score_and_preserves_reason() {
        use crate::focus::FocusScore;

        let mut soft = make_candidate("soft_01.cr3", Some("cr3"), 1024);
        soft.focus_score = Some(FocusScore {
            score: 5.0,
            width: 16,
            height: 16,
        });

        let criteria = SelectionCriteria {
            min_focus_score: Some(25.0),
            ..SelectionCriteria::default()
        };
        let mut report = evaluate_candidates(&[soft], &criteria);
        assert_eq!(report.kept, 0);
        assert_eq!(report.rejected, 1);

        let summary = apply_favorites(&mut report, &[String::from("soft_01.cr3")]);
        assert_eq!(summary.favorites_matched, 1);
        assert_eq!(report.kept, 1);
        assert_eq!(report.rejected, 0);
        assert_eq!(report.items[0].decision, SelectionDecision::Keep);
        assert_eq!(
            report.items[0].overridden_rejection_reasons,
            vec![RejectionReason::BelowMinFocusScore]
        );
    }

    #[test]
    fn evaluate_candidates_populates_deterministic_rejection_reason_counts() {
        use crate::focus::FocusScore;

        let mut keep = make_candidate("keep.cr3", Some("cr3"), 1024);
        keep.focus_score = Some(FocusScore {
            score: 25.0,
            width: 16,
            height: 16,
        });
        let empty_txt = make_candidate("empty.txt", Some("txt"), 0);
        let missing_focus = make_candidate("soft.cr3", Some("cr3"), 1024);

        let all_kept =
            evaluate_candidates(std::slice::from_ref(&keep), &SelectionCriteria::default());
        assert!(all_kept.rejection_reason_counts.is_empty());

        let criteria = SelectionCriteria {
            min_focus_score: Some(10.0),
            ..SelectionCriteria::default()
        };
        let report = evaluate_candidates(&[keep, empty_txt, missing_focus], &criteria);
        let keys: Vec<&str> = report
            .rejection_reason_counts
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            vec!["BelowMinFocusScore", "EmptyFile", "UnsupportedExtension"]
        );
        assert_eq!(report.rejection_reason_counts["BelowMinFocusScore"], 2);
        assert_eq!(report.rejection_reason_counts["EmptyFile"], 1);
        assert_eq!(report.rejection_reason_counts["UnsupportedExtension"], 1);
    }

    #[test]
    fn apply_favorites_updates_rejection_reason_counts_when_overriding_rejects() {
        let soft = make_candidate("soft.cr3", Some("cr3"), 1024);
        let mut unreadable = make_candidate("broken.cr3", Some("cr3"), 1024);
        unreadable.unreadable = true;

        let criteria = SelectionCriteria {
            min_focus_score: Some(10.0),
            ..SelectionCriteria::default()
        };
        let mut report = evaluate_candidates(&[soft, unreadable], &criteria);
        assert_eq!(report.rejection_reason_counts["BelowMinFocusScore"], 2);
        assert_eq!(report.rejection_reason_counts["UnreadableFile"], 1);

        let _ = apply_favorites(&mut report, &[String::from("soft.cr3")]);
        assert_eq!(report.rejection_reason_counts["BelowMinFocusScore"], 1);
        assert_eq!(report.rejection_reason_counts["UnreadableFile"], 1);
    }
}
