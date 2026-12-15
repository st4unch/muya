//! Model-search settings shared by the broker and the sidecar.

use std::time::Duration;

use serde::{Deserialize, Serialize};

pub const SEARCH_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchCli {
    Claude,
    Codex,
    Opencode,
}

impl SearchCli {
    pub const ALL: [Self; 3] = [Self::Claude, Self::Codex, Self::Opencode];

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchMode {
    #[default]
    Weak,
    Always,
}

fn low() -> String {
    "low".into()
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SearchModel {
    pub cli: SearchCli,
    pub model: String,
    #[serde(default = "low")]
    pub effort: String,
    #[serde(default)]
    pub mode: SearchMode,
}

impl SearchModel {
    pub fn from_value(value: serde_json::Value) -> Option<Self> {
        let mut setting: Self = serde_json::from_value(value).ok()?;
        setting.model = setting.model.trim().to_owned();
        let valid_id = |text: &str, max| {
            !text.is_empty()
                && text.len() <= max
                && text.as_bytes()[0].is_ascii_alphanumeric()
                && text
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || b"-_./:+".contains(&ch))
        };
        let effort = setting.effort.as_str();
        let valid_effort = match setting.cli {
            SearchCli::Claude => matches!(effort, "low" | "medium" | "high" | "xhigh" | "max"),
            SearchCli::Codex => matches!(
                effort,
                "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
            ),
            SearchCli::Opencode => valid_id(effort, 24),
        };
        (valid_id(&setting.model, 128) && valid_effort).then_some(setting)
    }
}
