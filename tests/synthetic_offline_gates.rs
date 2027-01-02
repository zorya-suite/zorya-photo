use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use zorya_photo::{
    compute_dhash_64, escape_csv_field, hamming_distance_u64, is_colab_offload_feature_enabled,
    neutralize_csv_formula, validate_safe_relative_path, AiProviderConfig, Layer2AnalysisConfig,
};

struct TempSandbox {
    dir: PathBuf,
}

impl TempSandbox {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zorya_photo_synthetic_gates_{}_{}_{}",
            label,
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp sandbox dir");
        Self { dir }
    }
}

impl Drop for TempSandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn synthetic_gates_keep_ai_and_offload_disabled_by_default() {
    let ai_cfg = AiProviderConfig::default();
    assert!(!ai_cfg.enabled, "ai provider must default to disabled");

    let layer2_cfg = Layer2AnalysisConfig::default();
    assert!(
        !layer2_cfg.enabled,
        "layer2 analysis must default to disabled"
    );

    if !cfg!(feature = "colab-offload") {
        assert!(
            !is_colab_offload_feature_enabled(),
            "colab offload must be disabled without explicit feature"
        );
    }
}

#[test]
fn synthetic_csv_formula_neutralization_and_escaping() {
    assert_eq!(neutralize_csv_formula("=SUM(A1:A2)"), "'=SUM(A1:A2)");
    assert_eq!(neutralize_csv_formula("+cmd"), "'+cmd");
    assert_eq!(neutralize_csv_formula("-1+2"), "'-1+2");
    assert_eq!(neutralize_csv_formula("@import"), "'@import");
    assert_eq!(neutralize_csv_formula("normal.jpg"), "normal.jpg");

    assert_eq!(escape_csv_field("a,b"), "\"a,b\"");
    assert_eq!(escape_csv_field("a\"b"), "\"a\"\"b\"");
}

#[test]
fn synthetic_safe_relative_path_blocks_traversal() {
    assert!(validate_safe_relative_path("shoot/frame_001.txt").is_ok());
    assert!(validate_safe_relative_path("../escape.txt").is_err());
    assert!(validate_safe_relative_path("shoot/../../escape.txt").is_err());
    assert!(validate_safe_relative_path("/etc/passwd").is_err());
}

#[test]
fn synthetic_dhash_is_deterministic_in_memory_and_sandbox_is_isolated() {
    let sandbox = TempSandbox::new("dhash");
    let marker = sandbox.dir.join("synthetic_note.txt");
    fs::write(&marker, "synthetic-only-no-real-photo").expect("write synthetic marker");
    assert!(marker.exists());

    let mut gradient = vec![0u8; 32 * 32];
    for y in 0..32usize {
        for x in 0..32usize {
            gradient[y * 32 + x] = ((x * 7 + y) % 256) as u8;
        }
    }
    let h1 = compute_dhash_64(&gradient, 32, 32).expect("dhash for synthetic gradient");
    let h2 =
        compute_dhash_64(&gradient, 32, 32).expect("deterministic dhash for synthetic gradient");
    assert_eq!(h1, h2, "dhash must be deterministic");
    assert_eq!(hamming_distance_u64(h1, h2), 0);

    let inverted: Vec<u8> = gradient.iter().map(|v| 255 - v).collect();
    let h_inv = compute_dhash_64(&inverted, 32, 32).expect("dhash for inverted synthetic buffer");
    assert!(
        hamming_distance_u64(h1, h_inv) > 0,
        "inverted synthetic buffer should differ in dhash"
    );
}
