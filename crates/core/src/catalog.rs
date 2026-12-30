//! What Serge Code knows about models beyond what providers list: prices and
//! accepted reasoning efforts. Prices are US dollars per million tokens.

use crate::protocol::Usage;

pub struct ModelInfo {
    pub id: &'static str,
    pub input: f64,
    pub output: f64,
    /// Price of cached input, as a share of the input price.
    pub cached_share: f64,
    pub efforts: &'static [&'static str],
    pub images: bool,
}

/// Read from the providers' documentation on 2026-12-30.
const MODELS: &[ModelInfo] = &[
    ModelInfo { id: "mistral/mistral-large-4", input: 0.70, output: 2.10, cached_share: 0.1, efforts: &["low", "medium", "high"], images: true },
    ModelInfo { id: "mistral/mistral-5-flash", input: 0.21, output: 0.60, cached_share: 0.1, efforts: &["low", "high", "max"], images: true },
    ModelInfo { id: "mistral/mistral-5-nano", input: 0.105, output: 0.30, cached_share: 0.1, efforts: &["low", "high", "max"], images: true },
    ModelInfo { id: "mistral/mistral-small-latest", input: 0.15, output: 0.60, cached_share: 0.1, efforts: &["none", "high"], images: true },
    ModelInfo { id: "mistral/zai-glm-5-3", input: 1.40, output: 4.40, cached_share: 0.1, efforts: &["low", "high", "max"], images: false },
    ModelInfo { id: "mistral/zai-glm-5-4", input: 1.40, output: 4.40, cached_share: 0.1, efforts: &["low", "high", "max"], images: false },
];

pub fn lookup(reference: &str) -> Option<&'static ModelInfo> {
    MODELS.iter().find(|m| m.id == reference)
}

/// Cost of a usage in dollars, or `None` for a model whose price is unknown:
/// an unknown cost is shown as unknown, never as a wrong figure.
pub fn cost_usd(reference: &str, usage: &Usage) -> Option<f64> {
    let model = lookup(reference)?;
    let cached = usage.cached_tokens.min(usage.input_tokens) as f64;
    let fresh = usage.input_tokens as f64 - cached;
    Some((fresh * model.input + cached * model.input * model.cached_share + usage.output_tokens as f64 * model.output) / 1_000_000.0)
}

/// The effort a model accepts that is closest to the one asked for.
pub fn fit_effort(reference: &str, effort: &str) -> String {
    let Some(model) = lookup(reference) else {
        return effort.to_string();
    };
    if model.efforts.contains(&effort) {
        return effort.to_string();
    }
    const ORDER: &[&str] = &["none", "low", "medium", "high", "max"];
    let rank = |e: &str| ORDER.iter().position(|o| *o == e).unwrap_or(2) as i32;
    let wanted = rank(effort);
    model
        .efforts
        .iter()
        .min_by_key(|e| ((rank(e) - wanted).abs(), -rank(e)))
        .map(|e| e.to_string())
        .unwrap_or_else(|| effort.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_counts_cached_input_at_a_tenth() {
        let usage = Usage { input_tokens: 1_000_000, cached_tokens: 500_000, output_tokens: 100_000, requests: 1 };
        let cost = cost_usd("mistral/mistral-5-flash", &usage).unwrap();
        assert!((cost - (0.105 + 0.0105 + 0.06)).abs() < 1e-9);
        assert!(cost_usd("somewhere/unknown", &usage).is_none());
    }

    #[test]
    fn effort_falls_back_to_the_nearest_accepted() {
        assert_eq!(fit_effort("mistral/mistral-5-flash", "medium"), "high");
        assert_eq!(fit_effort("mistral/mistral-large-4", "max"), "high");
        assert_eq!(fit_effort("mistral/mistral-small-latest", "low"), "none");
        assert_eq!(fit_effort("x/unknown", "max"), "max");
    }
}
