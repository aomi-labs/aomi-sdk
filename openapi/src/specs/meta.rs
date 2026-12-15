use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::SpecHit;

#[derive(Debug, Serialize, Deserialize)]
pub struct SpecMeta {
    /// The package name; the key existing sidecars use.
    #[serde(rename = "platform")]
    pub name: String,
    pub source: String,
    pub source_url: String,
    pub fetched_at: DateTime<Utc>,
    pub upstream_version: Option<String>,
}

impl SpecMeta {
    pub fn from_hit(name: &str, hit: &SpecHit) -> Self {
        Self {
            name: name.to_string(),
            source: hit.source_kind.to_string(),
            source_url: hit.source_url.clone(),
            fetched_at: Utc::now(),
            upstream_version: hit.version.clone(),
        }
    }
}
