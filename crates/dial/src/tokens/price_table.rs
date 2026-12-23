//! The built-in price list: Anthropic, OpenAI and Google developer pricing
//! pages, December 2026.

use super::calendar::day_number;
use super::pricing::{Price, Rates};

/// Rates: input, output, 5-minute cache write, 1-hour cache write, cache read.
fn claude(id: &str, name: &str, [input, output, cw5, cw1, cr]: [f64; 5]) -> Price {
    let price = Price::new(
        "anthropic",
        Rates {
            input,
            output,
            cw5,
            cw1,
            cr,
        },
    )
    .named(id, name);
    Price {
        web_per_1k: 10.0,
        ..price
    }
}

/// Rates: input, cached input, output. Cache writes cost as much as input.
fn openai(id: &str, name: &str, [input, cr, output]: [f64; 3]) -> Price {
    Price::new(
        "openai",
        Rates {
            input,
            output,
            cw5: input,
            cw1: input,
            cr,
        },
    )
    .named(id, name)
}

/// Rates: input, output, cached input.
fn gemini(id: &str, name: &str, [input, output, cr]: [f64; 3]) -> Price {
    Price::new(
        "google",
        Rates {
            input,
            output,
            cw5: input,
            cw1: input,
            cr,
        },
    )
    .named(id, name)
}

fn gemini_cached(input: f64, output: f64) -> Price {
    let write = input * 1.25;
    Price::new(
        "google",
        Rates {
            input,
            output,
            cw5: write,
            cw1: write,
            cr: input * 0.05,
        },
    )
}

impl Price {
    fn new(vendor: &str, rates: Rates) -> Price {
        Price {
            vendor: vendor.into(),
            input: rates.input,
            output: rates.output,
            cw5: rates.cw5,
            cw1: rates.cw1,
            cr: rates.cr,
            ..Price::default()
        }
    }

    fn named(self, id: &str, name: &str) -> Price {
        Price {
            id: id.into(),
            name: name.into(),
            ..self
        }
    }

    /// Prompts above `at` tokens cost: input, output, 5-minute cache write,
    /// 1-hour cache write, cache read.
    fn long(self, at: i64, [input, output, cw5, cw1, cr]: [f64; 5]) -> Price {
        Price {
            long_at: at,
            long_input: input,
            long_output: output,
            long_cw5: cw5,
            long_cw1: cw1,
            long_cr: cr,
            ..self
        }
    }

    fn fast(self, multiplier: f64) -> Price {
        Price {
            fast: multiplier,
            ..self
        }
    }

    fn credits(self, rates: [f64; 3]) -> Price {
        Price {
            credits: rates.to_vec(),
            ..self
        }
    }

    fn legacy(self) -> Price {
        Price {
            legacy: true,
            ..self
        }
    }

    /// `next` applies from `day` (UTC) on.
    fn from(self, day: &str, next: Price) -> Price {
        let next = Price {
            id: self.id.clone(),
            name: self.name.clone(),
            ..next
        };
        let next_from = day_number(day).expect("a valid day") * 86_400;
        Price {
            next: Some(Box::new(next)),
            next_from,
            ..self
        }
    }
}

#[rustfmt::skip]
pub fn builtin() -> Vec<Price> {
    vec![
        // Anthropic
        claude("claude-fable-5-2", "Claude Fable 5.2", [8.0, 40.0, 10.0, 16.0, 0.2]).fast(2.0),
        claude("claude-mythos-5-2", "Claude Mythos 5.2", [8.0, 40.0, 10.0, 16.0, 0.2]).fast(2.0),
        claude("claude-fable-5-1", "Claude Fable 5.1", [10.0, 50.0, 12.5, 20.0, 0.25]),
        claude("claude-mythos-5-1", "Claude Mythos 5.1", [10.0, 50.0, 12.5, 20.0, 0.25]),
        claude("claude-fable-5", "Claude Fable 5", [10.0, 50.0, 12.5, 20.0, 1.0]),
        claude("claude-mythos-5", "Claude Mythos 5", [10.0, 50.0, 12.5, 20.0, 1.0]),
        claude("claude-opus-5-5", "Claude Opus 5.5", [4.0, 20.0, 5.0, 8.0, 0.2]).fast(2.0),
        claude("claude-opus-5", "Claude Opus 5", [5.0, 25.0, 6.25, 10.0, 0.5]).fast(2.0),
        claude("claude-opus-4-8", "Claude Opus 4.8", [5.0, 25.0, 6.25, 10.0, 0.5]),
        claude("claude-opus-4-7", "Claude Opus 4.7", [5.0, 25.0, 6.25, 10.0, 0.5]),
        claude("claude-opus-4-6", "Claude Opus 4.6", [5.0, 25.0, 6.25, 10.0, 0.5]).fast(6.0),
        claude("claude-opus-4-5", "Claude Opus 4.5", [5.0, 25.0, 6.25, 10.0, 0.5]),
        claude("claude-opus-4-1", "Claude Opus 4.1", [15.0, 75.0, 18.75, 30.0, 1.5]),
        claude("claude-opus-4", "Claude Opus 4", [15.0, 75.0, 18.75, 30.0, 1.5]),
        claude("claude-3-opus", "Claude 3 Opus", [15.0, 75.0, 18.75, 30.0, 1.5]).legacy(),
        claude("claude-sonnet-5-5", "Claude Sonnet 5.5", [2.0, 10.0, 2.5, 4.0, 0.1]),
        claude("claude-sonnet-5", "Claude Sonnet 5", [2.0, 10.0, 2.5, 4.0, 0.2]),
        claude("claude-sonnet-4-6", "Claude Sonnet 4.6", [3.0, 15.0, 3.75, 6.0, 0.3]),
        claude("claude-sonnet-4-5", "Claude Sonnet 4.5", [3.0, 15.0, 3.75, 6.0, 0.3]).long(200_000, [6.0, 22.5, 7.5, 12.0, 0.6]),
        claude("claude-sonnet-4", "Claude Sonnet 4", [3.0, 15.0, 3.75, 6.0, 0.3]).long(200_000, [6.0, 22.5, 7.5, 12.0, 0.6]),
        claude("claude-3-7-sonnet", "Claude Sonnet 3.7", [3.0, 15.0, 3.75, 6.0, 0.3]).legacy(),
        claude("claude-3-5-sonnet", "Claude Sonnet 3.5", [3.0, 15.0, 3.75, 6.0, 0.3]).legacy(),
        claude("claude-haiku-5-5", "Claude Haiku 5.5", [0.1, 0.5, 0.125, 0.2, 0.01]).long(100_000, [0.5, 2.5, 0.625, 1.0, 0.05]),
        claude("claude-haiku-4-5", "Claude Haiku 4.5", [1.0, 5.0, 1.25, 2.0, 0.1]),
        claude("claude-3-5-haiku", "Claude Haiku 3.5", [0.8, 4.0, 1.0, 1.6, 0.08]).legacy(),
        claude("claude-3-haiku", "Claude Haiku 3", [0.25, 1.25, 0.3, 0.5, 0.03]).legacy(),

        // OpenAI
        openai("gpt-6.3-astra", "GPT-6.3 Astra", [8.0, 0.4, 40.0]).credits([200.0, 10.0, 1000.0]),
        openai("gpt-6.2-astra", "GPT-6.2 Astra", [8.0, 0.4, 40.0]).credits([200.0, 10.0, 1000.0]),
        openai("gpt-6.2-sol", "GPT-6.2 Sol", [2.0, 0.1, 10.0]).credits([50.0, 2.5, 250.0]),
        openai("gpt-6.1-sol", "GPT-6.1 Sol", [2.0, 0.1, 10.0]).credits([50.0, 2.5, 250.0]),
        openai("gpt-6.1-terra", "GPT-6.1 Terra", [1.0, 0.05, 5.0]).credits([25.0, 1.25, 125.0]),
        openai("gpt-6-astra", "GPT-6 Astra", [10.0, 1.0, 50.0]),
        openai("gpt-6-sol", "GPT-6 Sol", [2.0, 0.2, 10.0]),
        openai("gpt-6-luna", "GPT-6 Luna", [0.1, 0.01, 0.5]).credits([2.5, 0.25, 12.5]),
        openai("gpt-5.6-sol", "GPT-5.6 Sol", [5.0, 0.5, 30.0]).credits([125.0, 12.5, 750.0]),
        openai("gpt-5.6-terra", "GPT-5.6 Terra", [2.0, 0.2, 12.0]).credits([50.0, 5.0, 300.0]),
        openai("gpt-5.6-luna", "GPT-5.6 Luna", [0.2, 0.02, 1.2]).credits([5.0, 0.5, 30.0]),
        openai("gpt-5.5", "GPT-5.5", [5.0, 0.5, 30.0]).long(272_000, [10.0, 45.0, 10.0, 10.0, 1.0]),
        openai("gpt-5.4", "GPT-5.4", [2.5, 0.25, 15.0]).long(272_000, [5.0, 22.5, 5.0, 5.0, 0.5]),
        openai("gpt-5.4-mini", "GPT-5.4 mini", [0.75, 0.075, 4.5]),
        openai("gpt-5.3-codex", "GPT-5.3 Codex", [1.75, 0.175, 14.0]),
        openai("gpt-5.2", "GPT-5.2", [1.75, 0.175, 14.0]),
        openai("gpt-5.2-codex", "GPT-5.2 Codex", [1.75, 0.175, 14.0]).legacy(),
        openai("gpt-5.1", "GPT-5.1", [1.25, 0.125, 10.0]),
        openai("gpt-5.1-codex", "GPT-5.1 Codex", [1.25, 0.125, 10.0]).legacy(),
        openai("gpt-5.1-codex-max", "GPT-5.1 Codex Max", [1.25, 0.125, 10.0]).legacy(),
        openai("gpt-5.1-codex-mini", "GPT-5.1 Codex mini", [0.25, 0.025, 2.0]).legacy(),
        openai("gpt-5", "GPT-5", [1.25, 0.125, 10.0]).legacy(),
        openai("gpt-5-codex", "GPT-5 Codex", [1.25, 0.125, 10.0]).legacy(),
        openai("gpt-5-mini", "GPT-5 mini", [0.25, 0.025, 2.0]).legacy(),
        openai("gpt-5-nano", "GPT-5 nano", [0.05, 0.005, 0.4]).legacy(),
        openai("gpt-4.1", "GPT-4.1", [2.0, 0.5, 8.0]),
        openai("gpt-4.1-mini", "GPT-4.1 mini", [0.4, 0.1, 1.6]).legacy(),
        openai("gpt-4o", "GPT-4o", [2.5, 1.25, 10.0]).legacy(),
        openai("o3", "o3", [2.0, 0.5, 8.0]).legacy(),
        openai("o4-mini", "o4-mini", [1.1, 0.275, 4.4]).legacy(),
        openai("codex-mini-latest", "codex-mini", [1.5, 0.375, 6.0]).legacy(),

        // Google
        // Gemini 4: from 12 Jan 2027 cache writes cost 1.25x input and reads 0.05x.
        gemini("gemini-4-carbon", "Gemini 4 Carbon", [4.0, 20.0, 0.2]).from("2027-01-12", gemini_cached(4.0, 20.0)),
        gemini("gemini-4-neon", "Gemini 4 Neon", [3.0, 15.0, 0.15]).from("2027-01-12", gemini_cached(3.0, 15.0)),
        gemini("gemini-4-hydrogen", "Gemini 4 Hydrogen", [1.5, 7.5, 0.075]).from("2027-01-12", gemini_cached(1.5, 7.5)),
        // Introductory prices through 31 Dec 2026, doubling on 1 Jan 2027.
        gemini("gemini-3.8-flash", "Gemini 3.8 Flash", [0.75, 3.75, 0.075]).from("2027-01-01", gemini("", "", [1.5, 7.5, 0.15])),
        gemini("gemini-3.6-flash", "Gemini 3.6 Flash", [0.75, 3.75, 0.075]).from("2027-01-01", gemini("", "", [1.5, 7.5, 0.15])),
        gemini("gemini-3.5-flash-lite", "Gemini 3.5 Flash-Lite", [0.3, 2.5, 0.03]),
        // Argon is not on the public price list; launch price as reported at release.
        gemini("gemini-4-argon", "Gemini 4 Argon", [2.0, 10.0, 0.1]).from("2027-01-12", gemini_cached(2.0, 10.0)),
        // Antigravity's original default model, priced as Gemini 3 / 3.1 Pro.
        gemini("gemini-pro-default", "Gemini Pro (Antigravity default)", [2.0, 12.0, 0.2]).legacy(),
        gemini("gemini-3.1-flash-lite", "Gemini 3.1 Flash-Lite", [0.25, 1.5, 0.025]),
        gemini("gemini-3.1-pro", "Gemini 3.1 Pro", [2.0, 12.0, 0.2]).long(200_000, [4.0, 18.0, 4.0, 4.0, 0.4]),
        gemini("gemini-3-pro", "Gemini 3 Pro", [2.0, 12.0, 0.2]).long(200_000, [4.0, 18.0, 4.0, 4.0, 0.4]).legacy(),
        gemini("gemini-3-flash", "Gemini 3 Flash", [0.5, 3.0, 0.05]),
        gemini("gemini-2.5-pro", "Gemini 2.5 Pro", [1.25, 10.0, 0.125]).long(200_000, [2.5, 15.0, 2.5, 2.5, 0.25]).legacy(),
        gemini("gemini-2.5-flash", "Gemini 2.5 Flash", [0.3, 2.5, 0.03]).legacy(),
        gemini("gemini-2.5-flash-lite", "Gemini 2.5 Flash-Lite", [0.1, 0.4, 0.01]),
    ]
}
