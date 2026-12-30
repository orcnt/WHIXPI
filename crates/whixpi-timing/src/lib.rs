pub mod branches;
pub mod chronos;
pub mod config;
pub mod miller;

pub use branches::{
    TimingBranchesResult, build_isolated_branches, build_isolated_branches_with_overrides,
};
pub use chronos::{apply_word_bridge, refine_chronos_2};
pub use config::TimingPipelineConfig;
pub use miller::{
    apply_sentence_bridge, apply_sentence_bridge_with_min_gap, segment_miller_2,
    segment_miller_2_with_overrides,
};

/// Converts a finite, non-negative timestamp in seconds to rounded integer milliseconds.
#[must_use]
pub(crate) fn seconds_to_ms(value: f64) -> Option<i64> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let scaled = (value * 1000.0).round();
    if !scaled.is_finite() || scaled > 9.0e15 {
        return None;
    }
    Some(scaled as i64)
}

/// Converts integer milliseconds to an exact 3-decimal seconds value.
#[must_use]
pub(crate) fn ms_to_seconds(ms: i64) -> f64 {
    (ms.max(0) as f64) / 1000.0
}

/// Turkish-aware single-char lowercase helper (handles `İ -> i` and `I -> ı`).
#[must_use]
pub(crate) fn tr_lower_char(ch: char) -> char {
    match ch {
        'İ' => 'i',
        'I' => 'ı',
        'Ç' => 'ç',
        'Ğ' => 'ğ',
        'Ö' => 'ö',
        'Ş' => 'ş',
        'Ü' => 'ü',
        'Â' => 'â',
        'Î' => 'î',
        'Û' => 'û',
        other => other.to_lowercase().next().unwrap_or(other),
    }
}

/// Turkish-aware lowercase string helper for dot/conjunction checks.
#[must_use]
pub(crate) fn tr_to_lowercase(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut iter = input.chars().peekable();
    while let Some(ch) = iter.next() {
        if ch == 'I' && iter.peek() == Some(&'\u{0307}') {
            let _ = iter.next();
            out.push('i');
        } else {
            out.push(tr_lower_char(ch));
        }
    }
    out
}
