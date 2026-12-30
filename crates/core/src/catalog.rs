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
    /// Context window, in tokens.
    pub context: u64,
}

const MISTRAL_5: &[&str] = &["low", "high", "max"];
const CLAUDE: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const GPT_TOP: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const GPT_SMALL: &[&str] = &["none", "low", "medium", "high", "xhigh", "max"];

const fn model(id: &'static str, input: f64, output: f64, cached_share: f64, efforts: &'static [&'static str], images: bool, context: u64) -> ModelInfo {
    ModelInfo { id, input, output, cached_share, efforts, images, context }
}

/// Read from the providers' documentation on 2026-12-30. Where a provider
/// does not publish the price of cached input, a tenth is assumed.
const MODELS: &[ModelInfo] = &[
    model("mistral/mistral-large-4", 0.70, 2.10, 0.1, &["low", "medium", "high"], true, 1_000_000),
    model("mistral/mistral-5-flash", 0.21, 0.60, 0.1, MISTRAL_5, true, 1_000_000),
    model("mistral/mistral-5-nano", 0.105, 0.30, 0.1, MISTRAL_5, true, 1_000_000),
    model("mistral/mistral-small-latest", 0.15, 0.60, 0.1, &["none", "high"], true, 256_000),
    model("mistral/zai-glm-5-3", 1.40, 4.40, 0.1, MISTRAL_5, false, 256_000),
    model("mistral/zai-glm-5-4", 1.40, 4.40, 0.1, MISTRAL_5, false, 1_000_000),
    model("anthropic/claude-fable-5-2", 8.0, 40.0, 0.025, CLAUDE, true, 1_000_000),
    model("anthropic/claude-opus-5-5", 4.0, 20.0, 0.05, CLAUDE, true, 1_000_000),
    model("anthropic/claude-sonnet-5-5", 2.0, 10.0, 0.05, CLAUDE, true, 1_000_000),
    model("anthropic/claude-haiku-5-5", 0.10, 0.50, 0.1, CLAUDE, true, 1_000_000),
    model("openai/gpt-6.3-astra", 8.0, 40.0, 0.1, GPT_TOP, true, 1_050_000),
    model("openai/gpt-6.2-sol", 2.0, 10.0, 0.1, GPT_TOP, true, 1_050_000),
    model("openai/gpt-6.1-terra", 1.0, 5.0, 0.1, GPT_SMALL, true, 1_050_000),
    model("openai/gpt-6-luna", 0.1, 0.5, 0.1, GPT_SMALL, true, 1_050_000),
];

/// The context window assumed for a model the catalogue does not know.
pub const UNKNOWN_CONTEXT: u64 = 128_000;

pub fn context(reference: &str) -> u64 {
    lookup(reference).map(|m| m.context).unwrap_or(UNKNOWN_CONTEXT)
}

/// The models of the catalogue for one provider, by its name in the configuration.
pub fn known(provider: &str) -> Vec<&'static ModelInfo> {
    MODELS.iter().filter(|m| m.id.split_once('/').map(|(p, _)| p == provider).unwrap_or(false)).collect()
}

pub fn lookup(reference: &str) -> Option<&'static ModelInfo> {
    MODELS.iter().find(|m| m.id == reference)
}

/// Cost of a usage in dollars, or `None` for a model whose price is unknown:
/// an unknown cost is shown as unknown, never as a wrong figure.
pub fn cost_usd(reference: &str, usage: &Usage) -> Option<f64> {
    let model = lookup(reference)?;
    let cached = usage.cached_tokens.min(usage.input_tokens) as f64;
    let fresh = usage.input_tokens as f64 - cached;
    // Writing to the cache, where it is billed apart, costs a quarter more than plain input.
    let written = usage.cache_write_tokens as f64 * model.input * 0.25;
    Some((fresh * model.input + cached * model.input * model.cached_share + written + usage.output_tokens as f64 * model.output) / 1_000_000.0)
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
        let usage = Usage { input_tokens: 1_000_000, cached_tokens: 500_000, output_tokens: 100_000, requests: 1, ..Usage::default() };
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
        assert_eq!(fit_effort("anthropic/claude-opus-5-5", "none"), "low");
        assert_eq!(context("openai/gpt-6.2-sol"), 1_050_000);
        assert_eq!(context("somewhere/else"), UNKNOWN_CONTEXT);
        assert_eq!(known("anthropic").len(), 4);
    }
}
