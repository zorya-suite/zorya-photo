use crate::focus::FocusScore;
use serde::Serialize;

/// Observed state of an eye for culling/annotation purposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum EyeState {
    Open,
    Closed,
    Unknown,
}

/// A single eye observation with optional side label, state, and local focus score.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EyeObservation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    pub state: EyeState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus_score: Option<FocusScore>,
}

/// Structured output returned by an [`EyeAnalyzer`] implementation.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct EyeAnalysisReport {
    pub eyes: Vec<EyeObservation>,
}

/// Trait boundary for future ML-backed (Option B) or manual/annotation-backed eye analyzers.
///
/// Implementations operate strictly on decoded 8-bit grayscale (`luma`) buffers and
/// must return `None` when analysis cannot be performed.
pub trait EyeAnalyzer {
    fn analyze_luma(&self, luma: &[u8], width: usize, height: usize) -> Option<EyeAnalysisReport>;
}

/// Validates a manual/XMP eye-state annotation string into [`EyeState`].
#[must_use]
pub fn validate_eye_state_tag(raw: &str) -> EyeState {
    match raw.trim().to_ascii_lowercase().as_str() {
        "open" => EyeState::Open,
        "closed" => EyeState::Closed,
        _ => EyeState::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_manual_eye_state_tags_case_insensitively() {
        assert_eq!(validate_eye_state_tag("open"), EyeState::Open);
        assert_eq!(validate_eye_state_tag("  OPEN "), EyeState::Open);
        assert_eq!(validate_eye_state_tag("Closed"), EyeState::Closed);
        assert_eq!(validate_eye_state_tag("blink?"), EyeState::Unknown);
        assert_eq!(validate_eye_state_tag(""), EyeState::Unknown);
    }
}
