use crate::model::{EvaluatedPhoto, SelectionDecision, SelectionReport};
use crate::raw_meta::preview_export_filename;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

/// Strict offline Content-Security-Policy shared by the local viewer and client gallery HTML.
///
/// Blocks all external network loads, form submissions, and base-URI overrides while allowing
/// the single-file inline stylesheet, inline script, and relative local preview images.
pub const OFFLINE_HTML_CSP: &str = "default-src 'none'; img-src 'self' data:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'; form-action 'none';";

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
/// (text placeholders for thumbnails, no external assets).
#[must_use]
pub fn render_selection_html(report: &SelectionReport) -> String {
    render_selection_html_with_options(report, &ViewerOptions::default())
}

/// Renders a self-contained static HTML contact sheet from `report` with explicit [`ViewerOptions`].
///
/// Groups cards into `Keep` and `Reject` sections while preserving `report.items` order within
/// each section, escapes all interpolated text and attributes, and embeds inline CSS and
/// optional vanilla-JS filtering with zero external assets.
#[must_use]
pub fn render_selection_html_with_options(
    report: &SelectionReport,
    options: &ViewerOptions,
) -> String {
    let dup_lookup = build_duplicate_lookup(report);
    let burst_lookup = build_burst_lookup(report);
    let focus_scored_count = report
        .items
        .iter()
        .filter(|item| item.candidate.focus_score.is_some())
        .count();
    let face_region_count: usize = report
        .items
        .iter()
        .filter_map(|item| item.candidate.face_regions.as_ref().map(Vec::len))
        .sum();
    let favorites_count = report
        .items
        .iter()
        .filter(|item| item.candidate.favorite)
        .count();

    let mut kept_items = Vec::new();
    let mut rejected_items = Vec::new();
    for item in &report.items {
        if item.decision.is_keep() {
            kept_items.push(item);
        } else {
            rejected_items.push(item);
        }
    }

    let mut out = String::with_capacity(6144);
    let _ = write!(
        out,
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n\
<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<meta http-equiv=\"Content-Security-Policy\" content=\"{OFFLINE_HTML_CSP}\">\n\
<meta name=\"referrer\" content=\"no-referrer\">\n\
<meta name=\"robots\" content=\"noindex, nofollow\">\n\
<title>zorya-photo Selection Report</title>\n\
<style>\n\
:root {{ color-scheme: dark light; font-family: system-ui, -apple-system, sans-serif; }}\n\
*, *::before, *::after {{ box-sizing: border-box; }}\n\
body {{ margin: 0; padding: 24px; background: #0f1115; color: #e6e8ec; line-height: 1.45; }}\n\
.skip-link {{ position: absolute; left: 16px; top: -48px; z-index: 100; background: #171b22; color: #e6e8ec; border: 1px solid #93c5fd; border-radius: 6px; padding: 8px 12px; text-decoration: none; font-size: 0.9rem; }}\n\
.skip-link:focus {{ top: 16px; }}\n\
.sr-only {{ position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border: 0; }}\n\
header {{ margin-bottom: 20px; padding-bottom: 14px; border-bottom: 1px solid #262b36; display: flex; flex-direction: column; gap: 12px; }}\n\
h1 {{ margin: 0; font-size: 1.35rem; }}\n\
h2 {{ margin: 22px 0 12px 0; font-size: 1.05rem; color: #d1d6e0; }}\n\
.stats {{ display: flex; flex-wrap: wrap; gap: 10px; font-size: 0.88rem; }}\n\
.stat {{ background: #171b22; border: 1px solid #262b36; border-radius: 6px; padding: 6px 10px; color: #b4bac6; }}\n\
.controls {{ display: flex; flex-wrap: wrap; gap: 10px; align-items: center; }}\n\
.controls input, .controls select {{ background: #171b22; color: #e6e8ec; border: 1px solid #323948; border-radius: 6px; padding: 8px 12px; font-size: 0.9rem; min-height: 36px; }}\n\
a:focus-visible, button:focus-visible, input:focus-visible, select:focus-visible, [tabindex=\"-1\"]:focus-visible {{ outline: 2px solid #93c5fd; outline-offset: 2px; }}\n\
.controls input[type=\"search\"] {{ min-width: 0; flex: 1 1 220px; max-width: 360px; }}\n\
.fav-toggle {{ display: inline-flex; align-items: center; gap: 6px; font-size: 0.9rem; color: #e6e8ec; cursor: pointer; min-height: 36px; }}\n\
.grid {{ display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 280px), 1fr)); gap: 16px; }}\n\
.card {{ background: #171b22; border: 1px solid #262b36; border-radius: 8px; padding: 14px; display: flex; flex-direction: column; gap: 8px; }}\n\
.card.is-hidden {{ display: none; }}\n\
.thumb-wrap {{ height: 160px; background: #101318; border-radius: 6px; display: flex; align-items: center; justify-content: center; overflow: hidden; color: #7c8596; font-size: 0.85rem; }}\n\
.thumb-wrap img {{ max-width: 100%; max-height: 100%; object-fit: contain; }}\n\
.row {{ display: flex; justify-content: space-between; align-items: baseline; gap: 8px; }}\n\
.badges {{ display: flex; gap: 6px; align-items: center; flex-wrap: wrap; }}\n\
.fname {{ font-weight: 600; word-break: break-all; }}\n\
.badge {{ font-size: 0.75rem; font-weight: 700; padding: 2px 8px; border-radius: 999px; letter-spacing: 0.02em; }}\n\
.keep {{ background: #163b29; color: #6ee7b7; border: 1px solid #225c40; }}\n"
    );
    out.push_str(
        "\
.reject { background: #3f1920; color: #fda4af; border: 1px solid #6b2935; }\n\
.badge-fav { background: #3b2f13; color: #fcd34d; border: 1px solid #785a1a; }\n\
.meta { font-size: 0.82rem; color: #b4bac6; margin: 0; }\n\
.empty { padding: 24px; text-align: center; color: #8c95a6; border: 1px dashed #2d3340; border-radius: 8px; }\n\
.site-footer { margin-top: 28px; padding-top: 14px; border-top: 1px solid #262b36; font-size: 0.82rem; color: #b4bac6; }\n\
@media (prefers-reduced-motion: reduce) {\n\
  *, *::before, *::after { animation-duration: 0.01ms !important; transition-duration: 0.01ms !important; scroll-behavior: auto !important; }\n\
}\n\
@media print {\n\
  body { background: #ffffff; color: #111827; padding: 12px; }\n\
  .skip-link, .controls { display: none; }\n\
  .stat, .card { background: #ffffff; border-color: #d1d5db; color: #111827; }\n\
  .meta, .site-footer { color: #374151; }\n\
  .card { break-inside: avoid; page-break-inside: avoid; }\n\
}\n\
</style>\n\
</head>\n<body>\n<a class=\"skip-link\" href=\"#main-content\">Skip to photos</a>\n<header>\n  <h1>zorya-photo Selection Report</h1>\n  <div class=\"stats\">\n",
    );

    let _ = writeln!(
        out,
        "    <span class=\"stat\">Scanned: {}</span>\n\
    <span class=\"stat\">Kept: {}</span>\n\
    <span class=\"stat\">Rejected: {}</span>\n\
    <span class=\"stat\">Duplicate groups: {}</span>\n\
    <span class=\"stat\">Burst groups: {}</span>\n\
    <span class=\"stat\">With focus: {}</span>\n\
    <span class=\"stat\">Face regions: {}</span>",
        report.total_scanned,
        report.kept,
        report.rejected,
        report.duplicate_group_count,
        report.burst_group_count,
        focus_scored_count,
        face_region_count
    );

    if favorites_count > 0 {
        let _ = writeln!(
            out,
            "    <span class=\"stat\">Favorites: {favorites_count}</span>"
        );
    }

    out.push_str(
        "  </div>\n\
  <div class=\"controls\" role=\"search\" aria-label=\"Filter photos\">\n\
    <label for=\"search-input\">Filter:</label>\n\
    <input id=\"search-input\" type=\"search\" placeholder=\"Search filename...\" aria-label=\"Search filename\">\n\
    <label for=\"decision-filter\">Decision:</label>\n\
    <select id=\"decision-filter\" aria-label=\"Decision filter\">\n\
      <option value=\"all\">All</option>\n\
      <option value=\"keep\">Keep</option>\n\
      <option value=\"reject\">Reject</option>\n\
    </select>\n\
    <label class=\"fav-toggle\"><input id=\"favorites-only\" type=\"checkbox\"> Favorites only</label>\n\
    <span id=\"filter-status\" class=\"sr-only\" role=\"status\" aria-live=\"polite\" aria-atomic=\"true\"></span>\n\
  </div>\n\
</header>\n<main id=\"main-content\" tabindex=\"-1\">\n",
    );

    render_section(
        &mut out,
        "Keep",
        "No kept photos.",
        &kept_items,
        &dup_lookup,
        &burst_lookup,
        options,
    );
    render_section(
        &mut out,
        "Reject",
        "No rejected photos.",
        &rejected_items,
        &dup_lookup,
        &burst_lookup,
        options,
    );

    out.push_str(
        "</main>\n\
<footer class=\"site-footer\">\n\
  Offline local report generated by zorya-photo. No cookies, no tracking, no external requests, and no browser storage used.\n\
</footer>\n\
<script>\n\
(function () {\n\
  var search = document.getElementById('search-input');\n\
  var select = document.getElementById('decision-filter');\n\
  var favOnly = document.getElementById('favorites-only');\n\
  var status = document.getElementById('filter-status');\n\
  var cards = document.querySelectorAll('.card');\n\
  function applyFilters() {\n\
    var q = (search && search.value ? search.value : '').toLowerCase();\n\
    var d = select && select.value ? select.value : 'all';\n\
    var f = !!(favOnly && favOnly.checked);\n\
    var visible = 0;\n\
    for (var i = 0; i < cards.length; i++) {\n\
      var card = cards[i];\n\
      var matchDecision = d === 'all' || card.getAttribute('data-decision') === d;\n\
      var hay = card.getAttribute('data-search') || '';\n\
      var matchSearch = q === '' || hay.indexOf(q) !== -1;\n\
      var matchFav = !f || card.getAttribute('data-favorite') === 'true';\n\
      if (matchDecision && matchSearch && matchFav) {\n\
        card.classList.remove('is-hidden');\n\
        visible += 1;\n\
      } else {\n\
        card.classList.add('is-hidden');\n\
      }\n\
    }\n\
    if (status) { status.textContent = 'Showing ' + visible + ' of ' + cards.length + ' photos.'; }\n\
  }\n\
  if (search) { search.addEventListener('input', applyFilters); }\n\
  if (select) { select.addEventListener('change', applyFilters); }\n\
  if (favOnly) { favOnly.addEventListener('change', applyFilters); }\n\
  applyFilters();\n\
})();\n\
</script>\n\
</body>\n</html>\n",
    );

    out
}

fn render_section(
    out: &mut String,
    title: &str,
    empty_message: &str,
    items: &[&EvaluatedPhoto],
    dup_lookup: &HashMap<&Path, usize>,
    burst_lookup: &HashMap<&Path, usize>,
    options: &ViewerOptions,
) {
    let _ = writeln!(out, "  <section aria-label=\"{}\">", escape_html(title));
    let _ = writeln!(out, "    <h2>{} ({})</h2>", escape_html(title), items.len());

    if items.is_empty() {
        let _ = writeln!(
            out,
            "    <div class=\"empty\">{}</div>",
            escape_html(empty_message)
        );
    } else {
        out.push_str("    <div class=\"grid\">\n");
        for item in items {
            render_card(out, item, dup_lookup, burst_lookup, options);
        }
        out.push_str("    </div>\n");
    }

    out.push_str("  </section>\n");
}

fn render_card(
    out: &mut String,
    item: &EvaluatedPhoto,
    dup_lookup: &HashMap<&Path, usize>,
    burst_lookup: &HashMap<&Path, usize>,
    options: &ViewerOptions,
) {
    let cand = &item.candidate;
    let escaped_name = escape_html(&cand.file_name);
    let escaped_search = escape_html(&cand.file_name.to_ascii_lowercase());
    let decision_attr = if item.decision.is_keep() {
        "keep"
    } else {
        "reject"
    };

    let fav_attr = if cand.favorite { "true" } else { "false" };

    let _ = writeln!(
        out,
        "      <article class=\"card\" data-decision=\"{decision_attr}\" data-search=\"{escaped_search}\" data-favorite=\"{fav_attr}\">"
    );
    out.push_str("        <div class=\"thumb-wrap\">");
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
    let fav_badge = if cand.favorite {
        "<span class=\"badge badge-fav\">★ Favorito</span>"
    } else {
        ""
    };

    let _ = writeln!(
        out,
        "        <div class=\"row\"><span class=\"fname\">{escaped_name}</span><span class=\"badges\">{fav_badge}<span class=\"badge {badge_class}\">{badge_label}</span></span></div>"
    );
    let _ = writeln!(
        out,
        "        <p class=\"meta\">Size: {} bytes</p>",
        cand.byte_size
    );

    if let Some(reasons) = reasons_html {
        let _ = writeln!(out, "        <p class=\"meta\">Reasons: {reasons}</p>");
    }

    if !item.overridden_rejection_reasons.is_empty() {
        let joined: Vec<String> = item
            .overridden_rejection_reasons
            .iter()
            .map(|r| escape_html(&r.to_string()))
            .collect();
        let _ = writeln!(
            out,
            "        <p class=\"meta\">Overridden reasons: {}</p>",
            joined.join(", ")
        );
    }

    if let Some(group_id) = dup_lookup.get(cand.path.as_path()) {
        let _ = writeln!(
            out,
            "        <p class=\"meta\">Duplicate group: #{group_id}</p>"
        );
    }

    if let Some(burst_id) = burst_lookup.get(cand.path.as_path()) {
        let _ = writeln!(
            out,
            "        <p class=\"meta\">Burst group: #{burst_id}</p>"
        );
    }

    if let Some(focus) = cand.focus_score {
        let _ = writeln!(
            out,
            "        <p class=\"meta\">Focus: {:.2} ({}x{})</p>",
            focus.score, focus.width, focus.height
        );
    }

    if let Some(dt) = cand.exif_datetime_original.as_deref() {
        let _ = writeln!(
            out,
            "        <p class=\"meta\">Captured: {}</p>",
            escape_html(dt)
        );
    }

    if let Some(face_scores) = cand.face_focus_scores.as_ref() {
        let formatted: Vec<String> = face_scores
            .iter()
            .map(|s| format!("{:.2}", s.score))
            .collect();
        let _ = writeln!(
            out,
            "        <p class=\"meta\">Face focus: [{}]</p>",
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
                "        <p class=\"meta\">XMP: {}</p>",
                parts.join(" | ")
            );
        }
    }

    out.push_str("      </article>\n");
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

fn build_burst_lookup(report: &SelectionReport) -> HashMap<&Path, usize> {
    let mut map = HashMap::new();
    for (idx, group) in report.burst_groups.iter().enumerate() {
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
        BurstGroup, DuplicateGroup, EmbeddedJpegPreviewInfo, EvaluatedPhoto, FaceRegion,
        PhotoCandidate, RejectionReason, XmpSummary,
    };
    use std::path::PathBuf;

    fn sample_candidate(name: &str) -> PhotoCandidate {
        PhotoCandidate {
            path: PathBuf::from(name),
            file_name: name.to_string(),
            extension: Some(String::from("cr3")),
            byte_size: 4096,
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
    fn renders_empty_report_cleanly() {
        let report = SelectionReport {
            total_scanned: 0,
            kept: 0,
            rejected: 0,
            rejection_reason_counts: Default::default(),
            duplicate_group_count: 0,
            duplicate_groups: Vec::new(),
            burst_group_count: 0,
            burst_groups: Vec::new(),
            favorites: None,
            selection_xmp_write: None,
            items: Vec::new(),
        };

        let html = render_selection_html(&report);
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("Scanned: 0"));
        assert!(html.contains("Burst groups: 0"));
        assert!(html.contains("With focus: 0"));
        assert!(html.contains("Face regions: 0"));
        assert!(html.contains("Keep (0)"));
        assert!(html.contains("Reject (0)"));
        assert!(html.contains("No kept photos."));
        assert!(html.contains("No rejected photos."));
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));
        assert!(html.contains(&format!(
            "http-equiv=\"Content-Security-Policy\" content=\"{OFFLINE_HTML_CSP}\""
        )));
        assert!(html.contains("<meta name=\"referrer\" content=\"no-referrer\">"));
        assert!(html.contains("<meta name=\"robots\" content=\"noindex, nofollow\">"));
        assert!(html.contains("minmax(min(100%, 280px), 1fr)"));
    }

    #[test]
    fn renders_summary_counts_sections_filter_attrs_print_css_and_escapes_malicious_names() {
        let mut kept_first = sample_candidate(r#"<script>alert(1)</script>.CR3"#);
        kept_first.embedded_preview = Some(EmbeddedJpegPreviewInfo {
            offset: 8,
            byte_len: 512,
        });
        kept_first.focus_score = Some(FocusScore {
            score: 123.45,
            width: 320,
            height: 240,
        });
        kept_first.face_regions = Some(vec![
            FaceRegion {
                x: 0.5,
                y: 0.5,
                w: 0.2,
                h: 0.2,
            },
            FaceRegion {
                x: 0.2,
                y: 0.3,
                w: 0.1,
                h: 0.1,
            },
        ]);
        kept_first.face_focus_scores = Some(vec![FocusScore {
            score: 88.50,
            width: 64,
            height: 64,
        }]);
        kept_first.sidecar_xmp_summary = Some(XmpSummary {
            rating: Some(5),
            label: Some(String::from(r#"Green" onmouseover="alert(2)"#)),
            title: Some(String::from("<b>Dawn</b>")),
            subjects: vec![String::from("alpine & peak")],
        });

        let kept_second = sample_candidate("kept_second.dng");
        let rejected_first = sample_candidate("rejected_only.dng");

        let report = SelectionReport {
            total_scanned: 3,
            kept: 2,
            rejected: 1,
            rejection_reason_counts: Default::default(),
            duplicate_group_count: 1,
            duplicate_groups: vec![DuplicateGroup {
                preview_hash: 0x1234,
                preview_len: 512,
                paths: vec![kept_first.path.clone(), rejected_first.path.clone()],
            }],
            burst_group_count: 1,
            burst_groups: vec![BurstGroup {
                directory: PathBuf::from(""),
                prefix: String::from("kept_"),
                start_timestamp: None,
                end_timestamp: None,
                numbers: vec![1, 2],
                paths: vec![kept_second.path.clone()],
            }],
            favorites: None,
            selection_xmp_write: None,
            items: vec![
                EvaluatedPhoto {
                    candidate: rejected_first,
                    decision: SelectionDecision::Reject(vec![RejectionReason::BelowMinSize]),
                    overridden_rejection_reasons: Vec::new(),
                },
                EvaluatedPhoto {
                    candidate: kept_first,
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: Vec::new(),
                },
                EvaluatedPhoto {
                    candidate: kept_second,
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: Vec::new(),
                },
            ],
        };

        let html = render_selection_html(&report);

        // Summary counts.
        assert!(html.contains("Scanned: 3"));
        assert!(html.contains("Kept: 2"));
        assert!(html.contains("Rejected: 1"));
        assert!(html.contains("Duplicate groups: 1"));
        assert!(html.contains("Burst groups: 1"));
        assert!(html.contains("Burst group: #1"));
        assert!(html.contains("With focus: 1"));
        assert!(html.contains("Face regions: 2"));

        // Keep/Reject section headings and ordering preserved within Keep section.
        let keep_heading = html.find("<h2>Keep (2)</h2>").expect("Keep heading");
        let reject_heading = html.find("<h2>Reject (1)</h2>").expect("Reject heading");
        assert!(keep_heading < reject_heading);

        let kept_1_pos = html
            .find("&lt;script&gt;alert(1)&lt;/script&gt;.CR3")
            .expect("kept 1");
        let kept_2_pos = html.find("kept_second.dng").expect("kept 2");
        let rej_pos = html.find("rejected_only.dng").expect("rejected 1");
        assert!(keep_heading < kept_1_pos);
        assert!(kept_1_pos < kept_2_pos);
        assert!(kept_2_pos < reject_heading);
        assert!(reject_heading < rej_pos);

        // Escaped in both text and data-search attribute; no unescaped injection or external URLs.
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(!html.contains("onmouseover=\"alert(2)\""));
        assert!(html.contains(
            "data-decision=\"keep\" data-search=\"&lt;script&gt;alert(1)&lt;/script&gt;.cr3\""
        ));
        assert!(html.contains("data-decision=\"reject\" data-search=\"rejected_only.dng\""));
        assert!(html.contains("@media print"));
        assert!(html.contains("id=\"search-input\""));
        assert!(html.contains("id=\"decision-filter\""));
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));

        // Thumbnails option still works cleanly.
        let html_with_thumbs = render_selection_html_with_options(
            &report,
            &ViewerOptions {
                include_preview_thumbnails: true,
            },
        );
        assert!(html_with_thumbs.contains("<img src=\"script&gt;_preview.jpg\""));
    }

    #[test]
    fn renders_favorite_badge_summary_count_and_favorites_only_filter() {
        let mut fav_override = sample_candidate("fav_override.txt");
        fav_override.favorite = true;

        let non_fav = sample_candidate("regular.cr3");

        let report_without_favs = SelectionReport {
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
                candidate: non_fav.clone(),
                decision: SelectionDecision::Keep,
                overridden_rejection_reasons: Vec::new(),
            }],
        };
        let html_no_fav = render_selection_html(&report_without_favs);
        assert!(!html_no_fav.contains("★ Favorito"));
        assert!(!html_no_fav.contains("Favorites:"));
        assert!(html_no_fav.contains("data-favorite=\"false\""));

        let report_with_fav = SelectionReport {
            total_scanned: 2,
            kept: 2,
            rejected: 0,
            rejection_reason_counts: Default::default(),
            duplicate_group_count: 0,
            duplicate_groups: Vec::new(),
            burst_group_count: 0,
            burst_groups: Vec::new(),
            favorites: None,
            selection_xmp_write: None,
            items: vec![
                EvaluatedPhoto {
                    candidate: fav_override,
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: vec![RejectionReason::UnsupportedExtension],
                },
                EvaluatedPhoto {
                    candidate: non_fav,
                    decision: SelectionDecision::Keep,
                    overridden_rejection_reasons: Vec::new(),
                },
            ],
        };
        let html = render_selection_html(&report_with_fav);
        assert!(html.contains("<span class=\"stat\">Favorites: 1</span>"));
        assert!(html.contains("<span class=\"badge badge-fav\">★ Favorito</span>"));
        assert!(html.contains("data-favorite=\"true\""));
        assert!(html.contains("data-favorite=\"false\""));
        assert!(html.contains("Overridden reasons: unsupported extension"));
        assert!(html.contains("id=\"favorites-only\""));
        assert!(html.contains("card.getAttribute('data-favorite') === 'true'"));
        assert!(html.contains("class=\"skip-link\" href=\"#main-content\""));
        assert!(html.contains("<main id=\"main-content\" tabindex=\"-1\">"));
        assert!(html.contains("role=\"search\" aria-label=\"Filter photos\""));
        assert!(html.contains("<label for=\"decision-filter\">Decision:</label>"));
        assert!(html.contains("id=\"filter-status\""));
        assert!(html.contains("aria-live=\"polite\""));
        assert!(html.contains("prefers-reduced-motion: reduce"));
        assert!(html.contains("<section aria-label=\"Keep\">"));
        assert!(html.contains("<section aria-label=\"Reject\">"));
        assert!(html.contains("<footer class=\"site-footer\">"));
        assert!(html.contains("No cookies, no tracking, no external requests"));
    }
}
