# zorya-photo

Minimal, deterministic Rust foundation (`v0.1.0`) for photo selection and culling.

## v0.1 Overview

`zorya-photo` discovers candidate image files from filesystem metadata, evaluates each candidate against deterministic selection criteria, and produces a structured `SelectionReport` via a pure library API and a thin CLI.

See [`docs/SPEC_v0.1.md`](docs/SPEC_v0.1.md) for the locked v0.1 specification, module contracts, and explicit non-goals.

### Architecture

- `src/model.rs`: Serializable domain types (`PhotoCandidate`, `SelectionCriteria`, `RejectionReason`, `SelectionDecision`, `EvaluatedPhoto`, `SelectionReport`).
- `src/scanner.rs`: Safe, deterministic directory traversal returning `Result<Vec<PhotoCandidate>, ScanError>`.
- `src/selector.rs`: Pure selection rules evaluating candidates against criteria.
- `src/lib.rs`: Public library API (`scan_and_select`) and module re-exports.
- `src/main.rs`: Thin `clap` CLI exposing human-readable summaries and `--json` output.

## Build & Test

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## CLI Usage

```bash
# Scan a directory with default criteria
cargo run -- /path/to/photos

# Enforce minimum/maximum byte sizes and scan subdirectories recursively
cargo run -- /path/to/photos --min-bytes 1024 --max-bytes 104857600 --recursive

# Emit machine-readable JSON output
cargo run -- /path/to/photos --recursive --json

# Display CLI options
cargo run -- --help
```

## License

Dual-licensed under `MIT OR Apache-2.0`. See [`LICENSE-MIT`](LICENSE-MIT) and [`LICENSE-APACHE`](LICENSE-APACHE).
