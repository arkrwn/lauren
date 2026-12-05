//! Local, advisory checks for a small set of explicit reply formats.
use serde_json::{Value, json};

const MAX_REPLY_BYTES: usize = 32 * 1024;

enum Format {
    Json,
    Numbered(u8),
}

impl Format {
    fn from_prompt(prompt: &str) -> Option<Self> {
        let directive = prompt.lines().next()?.trim().trim_end_matches('.');
        if directive.len() > 64 {
            return None;
        }
        let directive = directive.to_ascii_lowercase();
        if matches!(directive.as_str(), "json only" | "hanya json") {
            return Some(Self::Json);
        }
        let digits = directive
            .strip_prefix("exactly ")
            .and_then(|s| s.strip_suffix(" numbered items"))
            .or_else(|| {
                directive
                    .strip_prefix("tepat ")?
                    .strip_suffix(" poin bernomor")
            })?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let count: u8 = digits.parse().ok()?;
        (1..=20).contains(&count).then_some(Self::Numbered(count))
    }
}

pub(super) struct Review {
    format: Option<Format>,
    reply: Option<String>,
}

impl Review {
    pub(super) fn new(prompt: &str) -> Self {
        let format = Format::from_prompt(prompt);
        let reply = format.as_ref().map(|_| String::new());
        Self { format, reply }
    }

    pub(super) fn observe(&mut self, delta: &str) {
        if let Some(reply) = &mut self.reply {
            if delta.len() <= MAX_REPLY_BYTES - reply.len() {
                reply.push_str(delta);
            } else {
                self.reply = None;
            }
        }
    }

    pub(super) fn finish(self) -> Value {
        let (state, note) = match (self.format, self.reply) {
            (None, _) => (
                "not_checked",
                "No supported format found. Start the prompt with “JSON only” or “Exactly 3 numbered items”.",
            ),
            (Some(_), None) => (
                "not_checked",
                "The reply exceeded the local 32 KiB review limit.",
            ),
            (Some(Format::Json), Some(reply)) => {
                if serde_json::from_str::<Value>(&reply).is_ok() {
                    (
                        "passed",
                        "Reply is plain JSON. Its content was not verified.",
                    )
                } else {
                    (
                        "attention",
                        "Expected plain JSON without code fences or surrounding text.",
                    )
                }
            }
            (Some(Format::Numbered(count)), Some(reply)) => {
                let mut next = 1;
                let passed = reply.lines().filter_map(numbered_marker).all(|marker| {
                    let matched = marker == next;
                    next += 1;
                    matched && marker <= count
                }) && next == count + 1;
                if passed {
                    (
                        "passed",
                        "Top-level numbering matches the request. Item content was not verified.",
                    )
                } else {
                    (
                        "attention",
                        "Top-level numbered items do not match the requested count or sequence.",
                    )
                }
            }
        };
        json!({"state":state,"note":note})
    }
}

fn numbered_marker(line: &str) -> Option<u8> {
    let end = line.bytes().take_while(u8::is_ascii_digit).count();
    if end == 0 {
        return None;
    }
    let (digits, rest) = line.split_at(end);
    let text = rest
        .strip_prefix(". ")
        .or_else(|| rest.strip_prefix(") "))?;
    if text.trim().is_empty() {
        return None;
    }
    // An out-of-range marker is an error rather than invisible to this check.
    Some(digits.parse().unwrap_or(u8::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(prompt: &str, chunks: &[&str]) -> Value {
        let mut review = Review::new(prompt);
        for chunk in chunks {
            review.observe(chunk);
        }
        review.finish()
    }

    #[test]
    fn json_requires_a_complete_value_without_surrounding_text() {
        assert_eq!(
            check("Hanya JSON.\nExample.", &["{", r#""a":1}"#])["state"],
            "passed"
        );
        for reply in ["```json\n{}\n```", "{} followed by words", "{"] {
            assert_eq!(check("JSON only", &[reply])["state"], "attention");
        }
    }

    #[test]
    fn checks_simple_numbered_lists_without_counting_nested_items() {
        let directive = "Tepat 2 poin bernomor.\nDescribe the example.";
        assert_eq!(
            check(directive, &["1. First\n  1. Nested\n2) Last"])["state"],
            "passed"
        );
        for reply in [
            "1. First",
            "1. First\n1. Last",
            "2. First\n3. Last",
            "1. A\n2. B\n300. C",
        ] {
            assert_eq!(check(directive, &[reply])["state"], "attention");
        }
    }

    #[test]
    fn skips_ambiguous_or_over_limit_content_and_never_echoes_text() {
        assert_eq!(
            check("Quote:\nJSON only", &["private text"])["state"],
            "not_checked"
        );
        assert_eq!(
            check("Exactly 21 numbered items", &["private text"])["state"],
            "not_checked"
        );
        let result = check("JSON only", &[&"é".repeat(MAX_REPLY_BYTES / 2), "a"]);
        assert_eq!(result["state"], "not_checked");
        assert!(!result.to_string().contains('é'));
    }
}
