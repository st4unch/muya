use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReplyFormat {
    #[default]
    Toon,
    Json,
}

impl ReplyFormat {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "toon" => Some(Self::Toon),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}
