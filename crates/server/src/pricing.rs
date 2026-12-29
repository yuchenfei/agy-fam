use std::{collections::HashMap, sync::Arc, time::Duration};

use serde_json::Value;
use tokio::sync::RwLock;

// Offline fallback rates (USD per 1M tokens: input, cache_read, output),
// verified against models.dev and OpenRouter official provider pricing on 2026-12-29.
#[derive(Clone, Copy)]
struct Rate(f64, f64, f64);

#[derive(Clone)]
pub struct PricingCatalog(Arc<HashMap<String, Rate>>);

impl Default for PricingCatalog {
    fn default() -> Self {
        let rates = [
            ("gemini-4-neon", Rate(3., 0.15, 15.)),
            ("gemini-4-hydrogen", Rate(1.5, 0.075, 7.5)),
            ("gemini-helium", Rate(1.5, 0.075, 7.5)),
            ("gemini-4-carbon", Rate(4., 0.20, 20.)),
            ("gemini-4-argon", Rate(4., 0.20, 20.)),
            ("gemini-3.1-pro", Rate(2., 0.20, 12.)),
            ("gemini-3-flash", Rate(0.50, 0.05, 3.)),
            ("gemini-3.5-flash", Rate(1.50, 0.15, 9.)),
            ("gemini-3.6-flash", Rate(0.75, 0.075, 3.75)),
            ("gemini-3.7-flash", Rate(0.75, 0.075, 3.75)),
            ("gemini-3.8-flash", Rate(0.75, 0.075, 3.75)),
            ("gemini-3.1-flash-lite", Rate(0.25, 0.025, 1.50)),
            ("gemini-2.5-pro", Rate(1.25, 0.125, 10.)),
            ("gemini-2.5-flash", Rate(0.30, 0.03, 2.50)),
            ("gemini-2.5-flash-lite", Rate(0.10, 0.01, 0.40)),
            ("claude-opus-5-6", Rate(4., 0.20, 20.)),
            ("claude-sonnet-5-6", Rate(2., 0.10, 10.)),
            ("claude-opus-5-5", Rate(4., 0.20, 20.)),
            ("claude-sonnet-5-5", Rate(2., 0.10, 10.)),
            ("claude-haiku-5-5", Rate(0.10, 0.01, 0.50)),
            ("claude-opus-5", Rate(5., 0.50, 25.)),
            ("claude-opus-4-8", Rate(5., 0.50, 25.)),
            ("claude-opus-4-7", Rate(5., 0.50, 25.)),
            ("claude-opus-4-6", Rate(5., 0.50, 25.)),
            ("claude-opus-4-5", Rate(5., 0.50, 25.)),
            ("claude-sonnet-5", Rate(2., 0.20, 10.)),
            ("claude-sonnet-4-6", Rate(3., 0.30, 15.)),
            ("claude-sonnet-4-5", Rate(3., 0.30, 15.)),
            ("claude-sonnet-4", Rate(3., 0.30, 15.)),
            ("claude-haiku-4-5", Rate(1., 0.10, 5.)),
        ];
        Self(Arc::new(
            rates.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        ))
    }
}

pub(crate) fn canonical_model(model: &str) -> &str {
    match model.strip_prefix("MODEL_PLACEHOLDER_M") {
        Some("400" | "401" | "402") => "claude-opus-5-5",
        Some("403" | "404" | "405") => "claude-sonnet-5-5",
        Some("416" | "417" | "418" | "419" | "421") => "gemini-4-argon",
        Some("427" | "437" | "438") => "gemini-4-carbon",
        Some("525" | "526" | "527" | "528" | "529" | "530" | "531") => "gemini-4-hydrogen",
        Some("532" | "533" | "534" | "535" | "536") => "gemini-4-neon",
        _ => model,
    }
}

fn lookup_key(model: &str) -> String {
    let name = model.rsplit('/').next().unwrap_or(model);
    canonical_model(name).to_ascii_lowercase()
}

impl PricingCatalog {
    pub(crate) fn estimate(
        &self,
        model: &str,
        input: i64,
        cached: i64,
        output: i64,
    ) -> Option<f64> {
        let key = lookup_key(model);
        let mut name = key.as_str();
        loop {
            if let Some(&Rate(i, c, o)) = self.0.get(name) {
                // Output already includes thinking tokens.
                return Some(
                    (input as f64 * i + cached as f64 * c + output as f64 * o) / 1_000_000.,
                );
            }
            name = [
                "-trial",
                "-preview",
                "-high",
                "-medium",
                "-extra-low",
                "-low",
                "-xhigh",
                "-tiered",
                "-thinking",
            ]
            .iter()
            .find_map(|suffix| name.strip_suffix(suffix))?;
        }
    }

    fn from_models_dev(data: &Value) -> Result<Self, &'static str> {
        let mut catalog = Self::default();
        let rates = Arc::make_mut(&mut catalog.0);
        let mut updated = false;
        for provider in ["google", "anthropic"] {
            let Some(models) = data[provider]["models"].as_object() else {
                continue;
            };
            for (id, model) in models {
                let cost = &model["cost"];
                let price =
                    |field: &str| cost[field].as_f64().filter(|v| v.is_finite() && *v >= 0.);
                let (Some(input), Some(output)) = (price("input"), price("output")) else {
                    continue;
                };
                let key = lookup_key(id);
                let cached = if cost["cache_read"].is_null() {
                    rates.get(&key).map_or(input, |rate| rate.1)
                } else if let Some(rate) = price("cache_read") {
                    rate
                } else {
                    continue;
                };
                rates.insert(key, Rate(input, cached, output));
                updated = true;
            }
        }
        updated
            .then_some(catalog)
            .ok_or("no usable google or anthropic prices")
    }

    async fn fetch() -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let data = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()?
            .get("https://models.dev/api.json")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(Self::from_models_dev(&data)?)
    }

    pub async fn refresh_daily(shared: Arc<RwLock<Self>>) {
        let mut timer = tokio::time::interval(Duration::from_secs(24 * 60 * 60));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            match Self::fetch().await {
                Ok(catalog) => *shared.write().await = catalog,
                Err(err) => eprintln!("warning: models.dev pricing refresh failed: {err:?}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_historical_models_and_falls_back_through_variants() {
        let catalog = PricingCatalog::default();
        for (ids, expected) in [
            ([400, 401, 402].as_slice(), "claude-opus-5-5"),
            ([403, 404, 405].as_slice(), "claude-sonnet-5-5"),
            ([416, 417, 418, 419, 421].as_slice(), "gemini-4-argon"),
            ([427, 437, 438].as_slice(), "gemini-4-carbon"),
            (
                [525, 526, 527, 528, 529, 530, 531].as_slice(),
                "gemini-4-hydrogen",
            ),
            ([532, 533, 534, 535, 536].as_slice(), "gemini-4-neon"),
        ] {
            for id in ids {
                let model = format!("MODEL_PLACEHOLDER_M{id}");
                assert_eq!(canonical_model(&model), expected);
                assert_eq!(
                    catalog.estimate(&model, 1, 2, 3),
                    catalog.estimate(expected, 1, 2, 3)
                );
            }
        }
        for suffix in [
            "trial",
            "preview",
            "high",
            "medium",
            "low",
            "xhigh",
            "extra-low",
            "tiered",
            "thinking",
        ] {
            let name = format!("google/GEMINI-4-Neon-{suffix}-trial");
            assert_eq!(
                catalog.estimate(&name, 1_000_000, 2_000_000, 1_000_000),
                Some(18.3)
            );
        }
        assert_eq!(
            catalog.estimate("gemini-helium", 1_000_000, 2_000_000, 1_000_000),
            Some(9.15)
        );
        assert_eq!(
            catalog.estimate("claude-opus-5-6", 1_000_000, 0, 1_000_000),
            Some(24.)
        );
        assert_eq!(
            catalog.estimate("claude-sonnet-5-6", 1_000_000, 0, 1_000_000),
            Some(12.)
        );
        assert_eq!(catalog.estimate("MODEL_PLACEHOLDER_M999", 1, 2, 3), None);
        assert_eq!(catalog.estimate("gemini-4-neon-unknown", 1, 2, 3), None);
    }

    #[test]
    fn models_dev_overrides_and_extends_only_supported_providers() {
        let data = json!({
            "google":{"models":{
                "gemini-4-neon":{"cost":{"input":7,"cache_read":1,"output":11}},
                "gemini-4-neon-preview":{"cost":{"input":8,"cache_read":2,"output":12}},
                "broken":{"cost":{"input":-1,"output":1}}
            }},
            "anthropic":{"models":{"new-model":{"cost":{"input":2,"cache_read":0.5,"output":7}}}},
            "other":{"models":{"ignored":{"cost":{"input":1,"cache_read":1,"output":1}}}}
        });
        let catalog = PricingCatalog::from_models_dev(&data).unwrap();
        let price = |name| catalog.estimate(name, 1_000_000, 1_000_000, 1_000_000);
        assert_eq!(price("gemini-4-neon"), Some(19.));
        assert_eq!(price("gemini-4-neon-preview-trial"), Some(22.));
        assert_eq!(price("anthropic/new-model"), Some(9.5));
        assert_eq!(price("claude-opus-5"), Some(30.5));
        assert_eq!(price("broken"), None);
        assert_eq!(price("ignored"), None);
        assert!(PricingCatalog::from_models_dev(&json!({})).is_err());
    }
}
