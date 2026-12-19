pub(crate) use btel_core::reader::usage::{ModelUsage, from_wire, merge};

pub(crate) fn parse(text: &str) -> serde_json::Result<Vec<ModelUsage>> {
    serde_json::from_str(text)
}

pub(crate) fn to_json(entries: &[ModelUsage]) -> Option<String> {
    (!entries.is_empty()).then(|| serde_json::to_string(entries).expect("usage serializes"))
}
