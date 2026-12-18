use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: u32,
    pub sources: Vec<Source>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub assets: Option<u64>,
    pub records: Option<u64>,
    pub comments: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub source: String,
    pub instance: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_hash: Option<String>,
    #[serde(default)]
    pub expected: Counts,
    #[serde(default)]
    pub assets: Vec<Asset>,
    #[serde(default)]
    pub records: Vec<Record>,
    #[serde(default)]
    pub comments: Vec<Comment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_comments: Vec<Comment>,
    #[serde(default)]
    pub skipped: u64,
    #[serde(default)]
    pub gaps: Vec<Gap>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct Gap {
    pub code: String,
    pub entity: String,
    pub key: String,
    #[serde(default)]
    pub detail: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct Asset {
    pub id: String,
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    pub kind: String,
    pub day_hint: Option<String>,
    pub captured_at: Option<String>,
    pub author_id: Option<String>,
    pub author_name: Option<String>,
    #[serde(default)]
    pub metadata: Value,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: String,
    pub kind: String,
    pub text: String,
    pub assets: Vec<String>,
    pub date: Option<String>,
    pub published_at: Option<String>,
    pub updated_at: Option<String>,
    pub author_id: Option<String>,
    pub author_name: Option<String>,
    #[serde(default)]
    pub metadata: Value,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct Comment {
    pub id: String,
    pub target_kind: String,
    pub target_id: String,
    pub author_id: String,
    pub author_name: Option<String>,
    pub parent_id: Option<String>,
    pub body: String,
    pub time_raw: Option<String>,
    pub updated_at: Option<String>,
    pub at_ms: Option<i64>,
    pub attachment_id: Option<String>,
    #[serde(default)]
    pub metadata: Value,
}
