//! Model ids and names: every provider spells them its own way.

use super::pricing::price_for;
use regex_lite::Regex;
use std::sync::OnceLock;

/// Other names a listed model goes by.
pub fn alias(id: &str) -> Option<&'static str> {
    Some(match id {
        "sonnet" => "claude-sonnet-5-5",
        "opus" | "opusplan" => "claude-opus-5-5",
        "haiku" => "claude-haiku-5-5",
        "fable" => "claude-fable-5-2",
        "claude-sonnet-4-0" => "claude-sonnet-4",
        "claude-opus-4-0" => "claude-opus-4",
        "gemini-3.1-pro-preview" => "gemini-3.1-pro",
        "gemini-3-pro-preview" => "gemini-3-pro",
        "gemini-3-flash-preview" => "gemini-3-flash",
        _ => return None,
    })
}

/// Models that appear in logs but have no public API price.
fn unpriced_name(id: &str) -> Option<&'static str> {
    Some(match id {
        "chatgpt-web" => "ChatGPT web model",
        "gpt-reserve" => "GPT Reserve",
        "codex-unknown" => "Codex (model not recorded)",
        _ => return None,
    })
}

struct Patterns {
    date: Regex,
    bedrock_version: Regex,
    gemini_letter: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        date: Regex::new(r"[-@]20\d{2}-?\d{2}-?\d{2}$").expect("date pattern"),
        bedrock_version: Regex::new(r"-v\d+(:\d+)?$").expect("version pattern"),
        // Antigravity tags Gemini serving variants with one-letter suffixes ("-n", "-a").
        gemini_letter: Regex::new(r"^(gemini-.*\d.*?)(-[a-z])+$").expect("letter pattern"),
    })
}

/// Maps provider spellings (dates, regions, [1m] suffixes) to one id.
pub fn normalize(model: &str) -> String {
    const PREFIXES: [&str; 9] = [
        "models/",
        "anthropic/",
        "openai/",
        "google/",
        "us.anthropic.",
        "eu.anthropic.",
        "apac.anthropic.",
        "global.anthropic.",
        "anthropic.",
    ];
    let lower = model.trim().to_lowercase();
    let mut s = lower.strip_suffix("[1m]").unwrap_or(&lower);
    for p in PREFIXES {
        s = s.strip_prefix(p).unwrap_or(s);
    }
    let s = patterns().bedrock_version.replace(s, "");
    let s = patterns().date.replace(&s, "");
    // Codex's ChatGPT mode logs the effort as part of the id ("chatgpt-web/high").
    if s.starts_with("chatgpt-web/") {
        return "chatgpt-web".into();
    }
    s.into_owned()
}

/// Strips serving variants off a normalized id ("-thinking", "-high", "-n").
pub fn base(id: &str) -> &str {
    const VARIANTS: [&str; 13] = [
        "-thinking",
        "-preview",
        "-latest",
        "-high",
        "-medium",
        "-low",
        "-xhigh",
        "-max",
        "-fast",
        "-exp",
        "-tiered",
        "-control",
        "-default",
    ];
    let mut base = id;
    while let Some(shorter) = VARIANTS.iter().find_map(|v| base.strip_suffix(v)) {
        base = shorter;
    }
    match patterns()
        .gemini_letter
        .captures(base)
        .and_then(|m| m.get(1))
    {
        Some(m) => &base[..m.end()],
        None => base,
    }
}

/// Who makes a model, guessed from its id.
pub fn vendor(model: &str) -> String {
    let id = normalize(model);
    if let Some(p) = price_for(&id).filter(|p| !p.vendor.is_empty()) {
        return p.vendor.clone();
    }
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| id.starts_with(p));
    if starts(&["claude"]) || matches!(id.as_str(), "sonnet" | "opus" | "haiku" | "fable") {
        "anthropic"
    } else if starts(&["gpt", "o1", "o3", "o4", "codex", "chatgpt"]) {
        "openai"
    } else if starts(&["gemini", "gemma"]) {
        "google"
    } else {
        "other"
    }
    .into()
}

/// A readable model name ("Claude Opus 5.5", "GPT-6.1 Sol").
pub fn name(model: &str) -> String {
    let id = normalize(model);
    if id.is_empty() {
        return "Unknown model".into();
    }
    let Some(p) = price_for(&id).filter(|p| !p.name.is_empty()) else {
        return unpriced_name(&id).map_or_else(|| prettify(&id), String::from);
    };
    if normalize(&p.id) == id || alias(&id) == Some(&p.id) {
        return p.name.clone();
    }
    // A variant of a known model ("-thinking", "-high"): keep the suffix visible.
    let suffix = id.strip_prefix(p.id.as_str()).unwrap_or(&id);
    let suffix = prettify(suffix.strip_prefix('-').unwrap_or(suffix));
    format!("{} {suffix}", p.name).trim().into()
}

/// Turns "claude-opus-4-6" into "Claude Opus 4.6" and "gpt-6-luna" into
/// "GPT-6 Luna".
fn prettify(id: &str) -> String {
    if let Some(rest) = id.strip_prefix("gpt-") {
        let mut words = rest.split('-');
        let version = words.next().unwrap_or_default();
        return std::iter::once(format!("GPT-{version}"))
            .chain(words.map(title))
            .collect::<Vec<_>>()
            .join(" ");
    }
    let is_number = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit());
    let mut words: Vec<String> = Vec::new();
    let mut in_version = false;
    for w in id.split('-') {
        match words.last_mut() {
            Some(version) if in_version && is_number(w) && w.len() <= 2 => {
                version.push('.');
                version.push_str(w);
            }
            _ => {
                in_version = is_number(w);
                words.push(title(w));
            }
        }
    }
    words.join(" ")
}

fn title(w: &str) -> String {
    let mut chars = w.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_ids() {
        for (id, want) in [
            ("claude-opus-4-5-20251101", "claude-opus-4-5"),
            ("Claude-Sonnet-4-5[1m]", "claude-sonnet-4-5"),
            ("us.anthropic.claude-sonnet-4-5-v1:0", "claude-sonnet-4-5"),
            ("anthropic/claude-haiku-4-5", "claude-haiku-4-5"),
            ("models/gemini-2.5-pro", "gemini-2.5-pro"),
            ("chatgpt-web/extra-high", "chatgpt-web"),
            ("gpt-5.4", "gpt-5.4"),
            ("global.anthropic.claude-opus-4-6-v1", "claude-opus-4-6"),
            ("  CLAUDE-OPUS-5-5  ", "claude-opus-5-5"),
            ("openai/gpt-6.1-sol", "gpt-6.1-sol"),
            (
                "eu.anthropic.claude-3-5-sonnet-20241022-v2:0",
                "claude-3-5-sonnet",
            ),
        ] {
            assert_eq!(normalize(id), want, "{id}");
        }
    }

    #[test]
    fn names() {
        for (id, want) in [
            ("claude-opus-5-5", "Claude Opus 5.5"),
            ("sonnet", "Claude Sonnet 5.5"),
            ("claude-opus-4-6-thinking", "Claude Opus 4.6 Thinking"),
            ("claude-opus-9-1", "Claude Opus 9.1"),
            ("claude-3-9-20-300", "Claude 3.9.20 300"),
            ("gpt-7-nova-x", "GPT-7 Nova X"),
            ("gpt-reserve", "GPT Reserve"),
            ("antigravity-model-42", "Antigravity Model 42"),
            ("", "Unknown model"),
        ] {
            assert_eq!(name(id), want, "{id}");
        }
    }

    #[test]
    fn vendors() {
        for (id, want) in [
            ("claude-x", "anthropic"),
            ("o3-pro", "openai"),
            ("gemma-3", "google"),
            ("llama", "other"),
        ] {
            assert_eq!(vendor(id), want, "{id}");
        }
    }
}
