use clap::Parser;
use std::path::PathBuf;
use std::process::ExitCode;
use zorya_photo::{scan_and_select, SelectionCriteria, SelectionDecision, SelectionReport};

#[derive(Debug, Parser)]
#[command(
    name = "zorya-photo",
    version,
    about = "Minimal deterministic photo selection and culling CLI"
)]
struct Cli {
    /// Target directory containing photo files to evaluate
    path: PathBuf,

    /// Minimum file size in bytes required to keep a candidate
    #[arg(long, default_value_t = 0)]
    min_bytes: u64,

    /// Optional maximum file size in bytes allowed to keep a candidate
    #[arg(long)]
    max_bytes: Option<u64>,

    /// Traverse subdirectories recursively
    #[arg(short, long)]
    recursive: bool,

    /// Output the selection report as pretty-printed JSON
    #[arg(long)]
    json: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let criteria = SelectionCriteria {
        min_bytes: cli.min_bytes,
        max_bytes: cli.max_bytes,
        recursive: cli.recursive,
        ..SelectionCriteria::default()
    };

    let report = match scan_and_select(&cli.path, &criteria) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };

    if cli.json {
        match serde_json::to_string_pretty(&report) {
            Ok(json) => println!("{json}"),
            Err(err) => {
                eprintln!("error serializing report: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print_human_report(&report);
    }

    ExitCode::SUCCESS
}

fn print_human_report(report: &SelectionReport) {
    println!(
        "Scanned: {} | Kept: {} | Rejected: {}",
        report.total_scanned, report.kept, report.rejected
    );

    for item in &report.items {
        let path_display = item.candidate.path.display();
        let mut extras = Vec::new();
        if let Some(preview) = item.candidate.embedded_preview {
            extras.push(format!("preview: {} bytes", preview.byte_len));
        }
        if let Some(xmp) = item.candidate.embedded_xmp.as_deref() {
            extras.push(format!("xmp: {} bytes", xmp.len()));
        }
        if let Some(sidecar) = item.candidate.sidecar_xmp.as_deref() {
            extras.push(format!("sidecar_xmp: {} bytes", sidecar.len()));
        }
        if let Some(summary) = item.candidate.effective_xmp_summary() {
            if let Some(rating) = summary.rating {
                extras.push(format!("rating: {rating}"));
            }
            if let Some(label) = summary.label.as_deref() {
                extras.push(format!("label: {label}"));
            }
            if let Some(title) = summary.title.as_deref() {
                extras.push(format!("title: {title}"));
            }
            if !summary.subjects.is_empty() {
                extras.push(format!("subjects: {}", summary.subjects.len()));
            }
        }
        let extra_suffix = if extras.is_empty() {
            String::new()
        } else {
            format!(" [{}]", extras.join(", "))
        };

        match &item.decision {
            SelectionDecision::Keep => {
                println!(
                    "  [KEEP]   {} ({} bytes){}",
                    path_display, item.candidate.byte_size, extra_suffix
                );
            }
            SelectionDecision::Reject(reasons) => {
                let reason_text: Vec<String> = reasons.iter().map(ToString::to_string).collect();
                println!(
                    "  [REJECT] {} ({} bytes){} -> {}",
                    path_display,
                    item.candidate.byte_size,
                    extra_suffix,
                    reason_text.join(", ")
                );
            }
        }
    }
}
