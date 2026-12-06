//! Deliberately limited, local member tools. No provider, filesystem, network,
//! command, MCP, credential, or action runtime is reachable here.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Tool {
    TextStats,
    FormatJson,
}

impl Tool {
    pub(super) const ALL: [Self; 2] = [Self::TextStats, Self::FormatJson];

    fn bit(self) -> i64 {
        match self {
            Self::TextStats => 1,
            Self::FormatJson => 2,
        }
    }

    pub(super) fn mask(tools: &[Self]) -> Option<i64> {
        let mut mask = 0;
        for tool in tools {
            if mask & tool.bit() != 0 {
                return None;
            }
            mask |= tool.bit();
        }
        Some(mask)
    }

    pub(super) fn from_mask(mask: i64) -> Vec<Self> {
        Self::ALL
            .into_iter()
            .filter(|tool| mask & tool.bit() != 0)
            .collect()
    }

    pub(super) fn run(self, input: &str) -> Result<Value> {
        ensure!((1..=4096).contains(&input.len()), "Tool input limit.");
        match self {
            Self::TextStats => Ok(json!({
                "bytes": input.len(),
                "characters": input.chars().count(),
                "words": input.split_whitespace().count(),
                "lines": input.lines().count(),
            })),
            Self::FormatJson => {
                let value: Value = serde_json::from_str(input)?;
                let formatted = serde_json::to_string_pretty(&value)?;
                ensure!(formatted.len() <= 32 * 1024, "Tool output limit.");
                Ok(json!({"formatted":formatted}))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_rejects_duplicate_and_unknown_tools() {
        assert_eq!(Tool::mask(&Tool::ALL), Some(3));
        assert_eq!(Tool::mask(&[Tool::TextStats, Tool::TextStats]), None);
        assert!(serde_json::from_str::<Tool>(r#""external""#).is_err());
        assert!(Tool::FormatJson.run("[invalid]").is_err());
        assert_eq!(Tool::TextStats.run("a é\nz").unwrap()["words"], 3);
    }
}
