use crate::model::{SelectionDecision, SelectionReport};
use crate::raw_meta::preview_export_filename;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

/// Configuration options for rendering a static HTML contact sheet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ViewerOptions {
    /// When `true`, cards with an embedded preview emit an `<img>` tag referencing
    /// the relative `<stem>_preview.jpg` filename; when `false`, a text placeholder is used.
    pub include_preview_thumbnails: bool,
}

/// Escapes special HTML characters (`&`, `<`, `>`, `"`, `'`) to prevent markup or script injection.
#[must_use]
pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            other => out.push(other),
        }
    }
    out
}

/// Renders a self-contained static HTML contact sheet from `report` using default options
/// (text placeholders for thumbnails, no external assets or scripts).
#[must_use]
pub fn render_selection_html(report: &SelectionReport) -> String {
    render_selection_html_with_options(report, &ViewerOptions::default())
}

/// Renders a self-contained static HTML contact sheet from `report` with explicit [`ViewerOptions`].
///
/// Output preserves `report.items` ordering deterministically, escapes all interpolated text,
/// and uses inline CSS only with zero external assets, fonts, or scripts.
#[must_use]
pub fn render_selection_html_with_options(
    report: &SelectionReport,
    options: &ViewerOptions,
) -> String {
    let dup_lookup = build_duplicate_lookup(report);
    let mut out = String::with_capacity(4096);

    out.push_str(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n\
<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<title>zorya-photo Selection Report</title>\n\
<style>\n\
:root { color-scheme: dark light; font-family: system-ui, -apple-system, sans-serif; }\n\
body { margin: 0; padding: 24px; background: #0f1115; color: #e6e8ec; line-height: 1.45; }\n\
header { margin-bottom: 20px; padding-bottom: 12px; border-bottom: 1px solid #262b36; }\n\
h1 { margin: 0 0 8px 0; font-size: 1.25rem; }\n\
.stats { display: flex; flex-wrap: wrap; gap: 16px; font-size: 0.9rem; color: #b4bac6; }\n\
.grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(290px, 1fr)); gap: 16px; }\n\
.card { background: #171b22; border: 1px solid #262b36; border-radius: 8px; padding: 14px; display: flex; flex-direction: column; gap: 8px; }\n\
.thumb-wrap { height: 160px; background: #101318; border-radius: 6px; display: flex; align-items: center; justify-content: center; overflow: hidden; color: #7c8596; font-size: 0.85rem; }\n\
.thumb-wrap img { max-width: 100%; max-height: 100%; object-fit: contain; }\n\
.row { display: flex; justify-content: space-between; align-items: baseline; gap: 8px; }\n\
.fname { font-weight: 600; word-break: break-all; }\n\
.badge { font-size: 0.75rem; font-weight: 700; padding: 2px 8px; border-radius: 999px; }\n\
.keep { background: #163b29; color: #6ee7b7; }\n\
.reject { background: #3f1920; color: #fda4af; }\n\
.meta { font-size: 0.82rem; color: #b4bac6; margin: 0; }\n\
.empty { padding: 32px; text-align: center; color: #8c95a6; border: 1px dashed #2d3340; border-radius: 8px; }\n\
</style>\n\
</head>\n<body>\n<header>\n  <h1>zorya-photo Selection Report</h1>\n  <div class=\"stats\">\n",
    );

    let _ = writeln!(
        out,
        "    <span>Scanned: {}</span>\n    <span>Kept: {}</span>\n    <span>Rejected: {}</span>\n    <span>Duplicate groups: {}</span>",
        report.total_scanned, report.kept, report.rejected, report.duplicate_group_count
    );
    out.push_str("  </div>\n</header>\n<main>\n");

    if report.items.is_empty() {
        out.push_str("  <div class=\"empty\">No candidate photos found.</div>\n");
    } else {
        out.push_str("  <div class=\"grid\">\n");
        for item in &report.items {
            let cand = &item.candidate;
            let escaped_name = escape_html(&cand.file_name);

            out.push_str("    <article class=\"card\">\n");
            out.push_str("      <div class=\"thumb-wrap\">");
            if options.include_preview_thumbnails && cand.embedded_preview.is_some() {
                if let Some(filename) = preview_export_filename(&cand.path) {
                    let escaped_src = escape_html(&filename);
                    let _ = write!(
                        out,
                        "<img src=\"{escaped_src}\" alt=\"Preview for {escaped_name}\">"
                    );
                } else {
                    out.push_str("Preview unavailable");
                }
            } else if cand.embedded_preview.is_some() {
                out.push_str("Embedded preview present");
            } else {
                out.push_str("No preview");
            }
            out.push_str("</div>\n");

            let (badge_class, badge_label, reasons_html) = match &item.decision {
                SelectionDecision::Keep => ("keep", "KEEP", None),
                SelectionDecision::Reject(reasons) => {
                    let joined: Vec<String> = reasons
                        .iter()
                        .map(|r| escape_html(&r.to_string()))
                        .collect();
                    ("reject", "REJECT", Some(joined.join(", ")))
                }
            };

            let _ = writeln!(
                out,
                "      <div class=\"row\"><span class=\"fname\">{escaped_name}</span><span class=\"badge {badge_class}\">{badge_label}</span></div>"
            );
            let _ = writeln!(
                out,
                "      <p class=\"meta\">Size: {} bytes</p>",
                cand.byte_size
            );

            if let Some(reasons) = reasons_html {
                let _ = writeln!(out, "      <p class=\"meta\">Reasons: {reasons}</p>");
            }

            if let Some(group_id) = dup_lookup.get(cand.path.as_path()) {
                let _ = writeln!(
                    out,
                    "      <p class=\"meta\">Duplicate group: #{group_id}</p>"
                );
            }

            if let Some(focus) = cand.focus_score {
                let _ = writeln!(
                    out,
                    "      <p class=\"meta\">Focus: {:.2} ({}x{})</p>",
                    focus.score, focus.width, focus.height
                );
            }

            if let Some(face_scores) = cand.face_focus_scores.as_ref() {
                let formatted: Vec<String> = face_scores
                    .iter()
                    .map(|s| format!("{:.2}", s.score))
                    .collect();
                let _ = writeln!(
                    out,
                    "      <p class=\"meta\">Face focus: [{}]</p>",
                    formatted.join(", ")
                );
            }

            if let Some(summary) = cand.effective_xmp_summary() {
                let mut parts = Vec::new();
                if let Some(rating) = summary.rating {
                    parts.push(format!("rating={rating}"));
                }
                if let Some(label) = summary.label.as_deref() {
                    parts.push(format!("label={}", escape_html(label)));
                }
                if let Some(title) = summary.title.as_deref() {
                    parts.push(format!("title={}", escape_html(title)));
                }
                if !summary.subjects.is_empty() {
                    let escaped_subjects: Vec<String> =
                        summary.subjects.iter().map(|s| escape_html(s)).collect();
                    parts.push(format!("subjects=[{}]", escaped_subjects.join(", ")));
                }
                if !parts.is_empty() {
                    let _ = writeln!(
                        out,
                        "      <p class=\"meta\">XMP: {}</p>",
                        parts.join(" | ")
                    );
                }
            }

            out.push_str("    </article>\n");
        }
        out.push_str("  </div>\n");
    }

    out.push_str("</main>\n</body>\n</html>\n");
    out
}

fn build_duplicate_lookup(report: &SelectionReport) -> HashMap<&Path, usize> {
    let mut map = HashMap::new();
    for (idx, group) in report.duplicate_groups.iter().enumerate() {
        let group_id = idx + 1;
        for path in &group.paths {
            map.insert(path.as_path(), group_id);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::focus::FocusScore;
    use crate::model::{
        DuplicateGroup, EmbeddedJpegPreviewInfo, EvaluatedPhoto, PhotoCandidate, RejectionReason,
        XmpSummary,
    };
    use std::path::PathBuf;

    fn sample_candidate(name: &str) -> PhotoCandidate {
        PhotoCandidate {
            path: PathBuf::from(name),
            file_name: name.to_string(),
            extension: Some(String::from("cr3")),
            byte_size: 4096,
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
    fn renders_empty_report_cleanly() {
        let report = SelectionReport {
            total_scanned: 0,
            kept: 0,
            rejected: 0,
            duplicate_group_count: 0,
            duplicate_groups: Vec::new(),
            items: Vec::new(),
        };

        let html = render_selection_html(&report);
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("Scanned: 0"));
        assert!(html.contains("No candidate photos found."));
        assert!(!html.contains("<script"));
    }

    #[test]
    fn escapes_malicious_strings_and_renders_all_metadata_in_order() {
        let mut first = sample_candidate(r#"<script>alert(1)</script>.CR3"#);
        first.embedded_preview = Some(EmbeddedJpegPreviewInfo {
            offset: 8,
            byte_len: 512,
        });
        first.focus_score = Some(FocusScore {
            score: 123.45,
            width: 320,
            height: 240,
        });
        first.face_focus_scores = Some(vec![FocusScore {
            score: 88.50,
            width: 64,
            height: 64,
        }]);
        first.sidecar_xmp_summary = Some(XmpSummary {
            rating: Some(5),
            label: Some(String::from(r#"Green" onmouseover="alert(2)"#)),
            title: Some(String::from("<b>Dawn</b>")),
            subjects: vec![String::from("alpine & peak")],
        });

        let second = sample_candidate("second_rejected.dng");

        let report = SelectionReport {
            total_scanned: 2,
            kept: 1,
            rejected: 1,
            duplicate_group_count: 1,
            duplicate_groups: vec![DuplicateGroup {
                preview_hash: 0x1234,
                preview_len: 512,
                paths: vec![first.path.clone(), second.path.clone()],
            }],
            items: vec![
                EvaluatedPhoto {
                    candidate: first,
                    decision: SelectionDecision::Keep,
                },
                EvaluatedPhoto {
                    candidate: second,
                    decision: SelectionDecision::Reject(vec![RejectionReason::BelowMinSize]),
                },
            ],
        };

        let html_no_thumbs = render_selection_html(&report);
        assert!(!html_no_thumbs.contains("<script>"));
        assert!(!html_no_thumbs.contains("onmouseover=\"alert(2)\""));
        assert!(!html_no_thumbs.contains("<img "));
        assert!(html_no_thumbs.contains("&lt;script&gt;alert(1)&lt;/script&gt;.CR3"));
        assert!(html_no_thumbs.contains("Embedded preview present"));
        assert!(html_no_thumbs.contains("Focus: 123.45 (320x240)"));
        assert!(html_no_thumbs.contains("Face focus: [88.50]"));
        assert!(html_no_thumbs.contains("Duplicate group: #1"));
        assert!(html_no_thumbs.contains("rating=5"));
        assert!(html_no_thumbs.contains("alpine &amp; peak"));
        assert!(html_no_thumbs.contains("below minimum byte size"));

        let first_idx = html_no_thumbs
            .find("&lt;script&gt;")
            .expect("first card present");
        let second_idx = html_no_thumbs
            .find("second_rejected.dng")
            .expect("second card present");
        assert!(first_idx < second_idx, "report ordering must be preserved");

        let html_with_thumbs = render_selection_html_with_options(
            &report,
            &ViewerOptions {
                include_preview_thumbnails: true,
            },
        );
        assert!(html_with_thumbs.contains("<img src=\"script&gt;_preview.jpg\""));
    }
}
