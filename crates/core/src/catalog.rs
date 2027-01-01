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
    // Earlier models, still served: a session set on one must show its cost.
    model("anthropic/claude-opus-5", 5.0, 25.0, 0.1, CLAUDE, true, 1_000_000),
    model("anthropic/claude-opus-4-8", 5.0, 25.0, 0.1, CLAUDE, true, 1_000_000),
    model("anthropic/claude-fable-5-1", 10.0, 50.0, 0.025, CLAUDE, true, 1_000_000),
    model("anthropic/claude-sonnet-5", 2.0, 10.0, 0.1, CLAUDE, true, 1_000_000),
    model("anthropic/claude-sonnet-5-5", 2.0, 10.0, 0.05, CLAUDE, true, 1_000_000),
    model("anthropic/claude-haiku-5-5", 0.10, 0.50, 0.1, CLAUDE, true, 1_000_000),
    model("openai/gpt-6.3-astra", 8.0, 40.0, 0.1, GPT_TOP, true, 1_050_000),
    model("openai/gpt-6.2-sol", 2.0, 10.0, 0.1, GPT_TOP, true, 1_050_000),
    model("openai/gpt-6.1-terra", 1.0, 5.0, 0.1, GPT_SMALL, true, 1_050_000),
    model("openai/gpt-6-luna", 0.1, 0.5, 0.1, GPT_SMALL, true, 1_050_000),
    // Ollama's cloud, pay as you go: prices, cached input included, from
    // ollama.com/pricing on 2026-12-31; context, efforts and images from its
    // /api/show. Two models are cheaper off-peak; the usual price is counted.
    model("ollama-cloud/beam", 0.125, 0.40, 0.12, &["low", "medium", "high", "xhigh", "max"], false, 1_048_576),
    model("ollama-cloud/deepseek-v4.1-flash", 0.30, 1.20, 0.02, &["low", "high", "max"], true, 1_048_576),
    model("ollama-cloud/deepseek-v4-pro", 1.32, 3.96, 0.0333, &["low", "high", "max"], false, 1_048_576),
    model("ollama-cloud/ergo", 1.10, 3.30, 0.03, &[], false, 1_048_576),
    model("ollama-cloud/gemma4", 0.14, 0.40, 0.3571, &[], true, 262_144),
    model("ollama-cloud/glm-5.4", 1.40, 4.40, 0.1857, &["low", "high", "max"], true, 1_048_576),
    model("ollama-cloud/glm-5.3", 1.40, 4.40, 0.1857, &["low", "high", "max"], false, 1_048_576),
    model("ollama-cloud/glm-5.3-flash", 0.15, 0.50, 0.2, &["low", "high", "max"], true, 1_048_576),
    model("ollama-cloud/glm-5.2", 1.40, 4.40, 0.1857, &["high", "max"], false, 1_048_576),
    model("ollama-cloud/gpt-oss:120b", 0.15, 0.60, 0.0933, &["low", "medium", "high"], false, 131_072),
    model("ollama-cloud/gpt-oss:20b", 0.07, 0.30, 0.5, &["low", "medium", "high"], false, 131_072),
    model("ollama-cloud/hy4", 0.834, 2.501, 0.0504, &[], true, 1_048_576),
    model("ollama-cloud/inkling-2-small", 0.30, 1.00, 0.1, &["low", "medium", "high", "max"], true, 1_048_576),
    model("ollama-cloud/kimi-k3.2-flash", 0.30, 1.20, 0.02, &["low", "medium", "high", "max"], true, 1_048_576),
    model("ollama-cloud/kimi-k3.1-pro", 2.00, 10.00, 0.1, &["low", "medium", "high", "max"], true, 1_048_576),
    model("ollama-cloud/kimi-k3", 3.00, 15.00, 0.1, &["low", "high", "max"], true, 1_048_576),
    model("ollama-cloud/kimi-k2.7-code", 0.95, 4.00, 0.2, &[], true, 262_144),
    model("ollama-cloud/kimi-k2.6", 0.95, 4.00, 0.1684, &[], true, 262_144),
    model("ollama-cloud/mimo-v2.6-flash", 0.14, 0.28, 0.02, &[], true, 1_048_576),
    model("ollama-cloud/mimo-v2.6-pro", 0.435, 0.87, 0.0083, &[], true, 1_048_576),
    model("ollama-cloud/minimax-m3.1-flash", 0.15, 0.60, 0.1, &["low", "medium", "high", "xhigh", "max"], true, 1_000_000),
    model("ollama-cloud/minimax-m3", 0.60, 2.40, 0.2, &[], true, 512_000),
    model("ollama-cloud/mistral-large-4", 0.70, 2.10, 0.1, &[], true, 1_048_576),
    model("ollama-cloud/muse-spark-open", 1.25, 4.25, 0.12, &["low", "medium", "high", "xhigh"], true, 1_048_576),
    model("ollama-cloud/nemotron-3.5-super", 0.19, 0.63, 0.1316, &["medium"], true, 262_144),
    model("ollama-cloud/nemotron-3-super", 0.015, 0.60, 1.0, &[], false, 262_144),
    model("ollama-cloud/nemotron-3-ultra", 0.10, 3.00, 1.0, &[], false, 262_144),
];

/// The context window assumed for a model the catalogue does not know.
pub const UNKNOWN_CONTEXT: u64 = 128_000;

/// The context windows the providers themselves announced, for the models
/// the catalogue does not know (those of OpenRouter, of a local server).
static LEARNED: std::sync::RwLock<std::collections::BTreeMap<String, u64>> = std::sync::RwLock::new(std::collections::BTreeMap::new());

/// Keeps the context window a provider announced for one of its models.
pub fn learn_context(reference: &str, tokens: u64) {
    if tokens > 0 {
        LEARNED.write().unwrap().insert(reference.to_string(), tokens);
    }
}

pub fn context(reference: &str) -> u64 {
    lookup(reference).map(|m| m.context).or_else(|| LEARNED.read().unwrap().get(reference).copied()).unwrap_or(UNKNOWN_CONTEXT)
}

/// The models of the catalogue for one provider, by its name in the configuration.
pub fn known(provider: &str) -> Vec<&'static ModelInfo> {
    MODELS.iter().filter(|m| m.id.split_once('/').map(|(p, _)| p == provider).unwrap_or(false)).collect()
}

pub fn lookup(reference: &str) -> Option<&'static ModelInfo> {
    let exact = |id: &str| MODELS.iter().find(|m| m.id == id);
    // Ollama names a model `family:tag`, and prices the family: `gemma4:31b` costs what `gemma4` does.
    exact(reference).or_else(|| reference.rsplit_once(':').and_then(|(family, _)| exact(family)))
}

/// Cost of a usage in dollars, or `None` for a model whose price is unknown:
/// an unknown cost is shown as unknown, never as a wrong figure.
pub fn cost_usd(reference: &str, usage: &Usage) -> Option<f64> {
    if usage.billed_nanos > 0 {
        return Some(usage.billed_nanos as f64 / 1e9);
    }
    let model = lookup(reference)?;
    let cached = usage.cached_tokens.min(usage.input_tokens) as f64;
    let fresh = usage.input_tokens as f64 - cached;
    // Writing to the cache, where it is billed apart (Anthropic, kept one hour),
    // costs twice the plain input: once as input above, once more here.
    let written = usage.cache_write_tokens as f64 * model.input;
    Some((fresh * model.input + cached * model.input * model.cached_share + written + usage.output_tokens as f64 * model.output) / 1_000_000.0)
}

/// The efforts, from the cheapest to the most careful.
const ORDER: &[&str] = &["none", "low", "medium", "high", "xhigh", "max"];

/// Where an effort stands among all of them; an unknown word stands in the middle.
pub fn effort_rank(effort: &str) -> usize {
    ORDER.iter().position(|o| *o == effort).unwrap_or(2)
}

/// The same model at its own maker, for one that is reached through
/// OpenRouter: "openrouter/mistralai/mistral-5-flash" is "mistral/mistral-5-flash".
fn at_its_maker(reference: &str) -> Option<&'static ModelInfo> {
    let (maker, name) = reference.strip_prefix("openrouter/")?.split_once('/')?;
    let maker = match maker {
        "mistralai" => "mistral",
        other => other,
    };
    lookup(&format!("{maker}/{name}")).or_else(|| lookup(&format!("{maker}/{}", name.replace('.', "-"))))
}

/// The efforts a model can be asked for, from the cheapest to the most
/// careful. A model nobody knows is given the usual ones: what it does not
/// have, its provider brings to the closest it has.
pub fn efforts(reference: &str) -> Vec<String> {
    let known = lookup(reference).or_else(|| at_its_maker(reference)).map(|model| model.efforts).filter(|efforts| !efforts.is_empty());
    known.unwrap_or(&["low", "medium", "high", "max"]).iter().map(|e| e.to_string()).collect()
}

/// The effort a model accepts that is closest to the one asked for.
pub fn fit_effort(reference: &str, effort: &str) -> String {
    let Some(model) = lookup(reference) else {
        return effort.to_string();
    };
    if model.efforts.contains(&effort) {
        return effort.to_string();
    }
    let rank = |e: &str| effort_rank(e) as i32;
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
    fn a_model_the_catalogue_does_not_know_has_the_size_its_provider_tells() {
        assert_eq!(context("openrouter/somebody/some-model"), UNKNOWN_CONTEXT);
        learn_context("openrouter/somebody/some-model", 1_000_000);
        assert_eq!(context("openrouter/somebody/some-model"), 1_000_000);
        // What the catalogue knows is not replaced.
        learn_context("mistral/mistral-5-flash", 5);
        assert_eq!(context("mistral/mistral-5-flash"), 1_000_000);
    }

    #[test]
    fn cost_counts_cached_input_at_a_tenth() {
        let usage = Usage { input_tokens: 1_000_000, cached_tokens: 500_000, output_tokens: 100_000, requests: 1, ..Usage::default() };
        let cost = cost_usd("mistral/mistral-5-flash", &usage).unwrap();
        assert!((cost - (0.105 + 0.0105 + 0.06)).abs() < 1e-9);
        assert!(cost_usd("somewhere/unknown", &usage).is_none());
    }

    #[test]
    fn a_cache_kept_one_hour_is_written_at_twice_the_input_price() {
        let usage = Usage { input_tokens: 1_000_000, cached_tokens: 0, cache_write_tokens: 1_000_000, requests: 1, ..Usage::default() };
        assert!((cost_usd("anthropic/claude-opus-4-8", &usage).unwrap() - 10.0).abs() < 1e-9);
    }

    #[test]
    fn a_model_of_ollama_s_cloud_is_priced_by_its_family() {
        let usage = Usage { input_tokens: 1_000_000, cached_tokens: 500_000, output_tokens: 1_000_000, requests: 1, ..Usage::default() };
        // gpt-oss:20b has its own line; gemma4:31b is priced as gemma4.
        let cost = cost_usd("ollama-cloud/gpt-oss:20b", &usage).unwrap();
        assert!((cost - (0.5 * 0.07 + 0.5 * 0.035 + 0.30)).abs() < 1e-9, "{cost}");
        assert_eq!(lookup("ollama-cloud/gemma4:31b").map(|m| m.id), Some("ollama-cloud/gemma4"));
        assert!(lookup("ollama-cloud/unknown:1b").is_none());
        assert_eq!(context("ollama-cloud/kimi-k3"), 1_048_576);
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
        assert_eq!(known("anthropic").len(), 8);
    }
}
