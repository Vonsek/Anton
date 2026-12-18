//! Offline replay. With one-hot context features (role, provider, tier),
//! LinUCB's ridge matrix is diagonal. Each coordinate uses 1 + observations.
//! Scores never enter live routing or agent prompts.
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Version {
    #[default]
    Off,
    LinUcb1,
}

#[derive(Debug, Default)]
struct Samples {
    count: u32,
    successes: u32,
}
impl Samples {
    fn score(&self) -> f64 {
        let precision = 1.0 + f64::from(self.count);
        f64::from(self.successes) / precision + 0.5 / precision.sqrt()
    }
}

#[derive(Debug, Default)]
pub struct Shadow {
    contexts: BTreeMap<(String, String, i64), BTreeMap<(String, String), Samples>>,
}

pub struct Suggestion<'a> {
    pub provider: &'a str,
    pub role: &'a str,
    pub tier: i64,
    pub model: &'a str,
    pub effort: &'a str,
    pub samples: u32,
    pub successes: u32,
}

impl Shadow {
    pub(crate) fn observe(
        &mut self,
        role: &str,
        provider: &str,
        tier: i64,
        model: &str,
        effort: &str,
        success: bool,
    ) {
        if [role, provider, model, effort]
            .iter()
            .any(|v| v.trim().is_empty())
        {
            return;
        }
        if model.to_ascii_lowercase().contains("deepseek")
            && !model.to_ascii_lowercase().contains("flash")
        {
            return;
        }
        if provider == "antigravity" && !model.to_ascii_lowercase().contains("neon") {
            return;
        }
        let sample = self
            .contexts
            .entry((role.into(), provider.into(), tier))
            .or_default()
            .entry((model.into(), effort.into()))
            .or_default();
        sample.count += 1;
        sample.successes += u32::from(success);
    }

    pub fn suggestions(&self, version: Version) -> Vec<Suggestion<'_>> {
        if version == Version::Off {
            return Vec::new();
        }
        let mut results = Vec::new();
        for ((role, provider, tier), arms) in &self.contexts {
            let mut candidates = arms
                .iter()
                .filter(|(_, s)| s.count >= 5)
                .collect::<Vec<_>>();
            if candidates.len() < 2 {
                continue;
            }
            candidates.sort_by(|a, b| b.1.score().total_cmp(&a.1.score()));
            let ((model, effort), stats) = candidates[0];
            if stats.score() == candidates[1].1.score() {
                continue;
            }
            results.push(Suggestion {
                role,
                provider,
                tier: *tier,
                model,
                effort,
                samples: stats.count,
                successes: stats.successes,
            });
        }
        results
    }
}
