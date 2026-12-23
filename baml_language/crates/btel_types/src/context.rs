//! Owned execution context, independent of whether telemetry is enabled.

use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Debug, PartialEq)]
pub enum ContextValue {
    String(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

#[derive(Clone, Debug, Default, PartialEq)]
struct ContextData {
    metadata: BTreeMap<String, ContextValue>,
    distinct_id: Option<String>,
}

static EMPTY: ContextData = ContextData {
    metadata: BTreeMap::new(),
    distinct_id: None,
};

/// A frame owns one pointer, not a copy of its ancestor's metadata.
/// Empty roots need no allocation. Published versions are immutable.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Context(Option<Arc<ContextData>>);

/// Missing keys inherit; null values remove keys. A null identity inherits.
/// Tombstones must survive builder composition until invocation entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContextPatch {
    pub metadata: BTreeMap<String, Option<ContextValue>>,
    pub distinct_id: Option<String>,
}

impl ContextPatch {
    pub fn is_empty(&self) -> bool {
        self.metadata.is_empty() && self.distinct_id.is_none()
    }

    pub fn compose(&mut self, later: Self) {
        self.metadata.extend(later.metadata);
        if later.distinct_id.is_some() {
            self.distinct_id = later.distinct_id;
        }
    }
}

impl Context {
    /// Identity of an immutable version, not value equality (notably for NaN).
    pub fn same_version(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(left), Some(right)) => Arc::ptr_eq(left, right),
            (None, None) => true,
            _ => false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    pub fn metadata(&self) -> &BTreeMap<String, ContextValue> {
        &self.data().metadata
    }

    pub fn distinct_id(&self) -> Option<&str> {
        self.data().distinct_id.as_deref()
    }

    #[must_use]
    pub fn with_patch(&self, patch: &ContextPatch) -> Self {
        if patch.is_empty() {
            return self.clone();
        }
        let mut data = self.data().clone();
        for (key, value) in &patch.metadata {
            if let Some(value) = value {
                data.metadata.insert(key.clone(), value.clone());
            } else {
                data.metadata.remove(key);
            }
        }
        if let Some(id) = &patch.distinct_id {
            data.distinct_id = Some(id.clone());
        }
        if data.metadata.is_empty() && data.distinct_id.is_none() {
            Self::default()
        } else {
            Self(Some(Arc::new(data)))
        }
    }

    fn data(&self) -> &ContextData {
        self.0.as_deref().unwrap_or(&EMPTY)
    }
}

/// Validates the caller's launch metadata before observations are admitted.
pub fn parse_launch_context(value: &serde_json::Value) -> Result<Context, String> {
    use serde_json::Value;

    let object = value
        .as_object()
        .ok_or_else(|| "context must be a JSON object".to_owned())?;
    let mut patch = ContextPatch::default();
    for (key, value) in object {
        match (key.as_str(), value) {
            ("distinct_id", Value::Null) => {}
            ("distinct_id", Value::String(id)) => patch.distinct_id = Some(id.clone()),
            ("distinct_id", _) => return Err("context distinct_id must be a string or null".into()),
            ("metadata", Value::Object(metadata)) => {
                for (key, value) in metadata {
                    let scalar = match value {
                        Value::String(value) => ContextValue::String(value.clone()),
                        Value::Bool(value) => ContextValue::Bool(*value),
                        Value::Number(value) if value.is_i64() => {
                            ContextValue::Int(value.as_i64().expect("checked integer"))
                        }
                        Value::Number(value) if value.is_f64() => {
                            ContextValue::Float(value.as_f64().expect("checked float"))
                        }
                        _ => {
                            return Err(format!(
                                "context metadata[{key:?}] must be a string, int64, float64, or bool"
                            ));
                        }
                    };
                    patch.metadata.insert(key.clone(), Some(scalar));
                }
            }
            ("metadata", _) => return Err("context metadata must be an object".into()),
            _ => {
                return Err(format!(
                    "unknown context field {key:?}; expected distinct_id or metadata"
                ));
            }
        }
    }
    Ok(Context::default().with_patch(&patch))
}

pub fn launch_context_json(context: &Context) -> serde_json::Value {
    let metadata: serde_json::Map<String, serde_json::Value> = context
        .metadata()
        .iter()
        .map(|(key, value)| {
            let value = match value {
                ContextValue::String(value) => serde_json::Value::from(value.clone()),
                ContextValue::Bool(value) => serde_json::Value::from(*value),
                ContextValue::Int(value) => serde_json::Value::from(*value),
                ContextValue::Float(value) => serde_json::Value::from(*value),
            };
            (key.clone(), value)
        })
        .collect();
    serde_json::json!({ "distinct_id": context.distinct_id(), "metadata": metadata })
}

const _: () = assert!(std::mem::size_of::<Context>() == std::mem::size_of::<usize>());

#[cfg(test)]
mod tests {
    use super::*;

    fn patch(key: &str, value: Option<ContextValue>) -> ContextPatch {
        ContextPatch {
            metadata: [(key.to_owned(), value)].into(),
            distinct_id: None,
        }
    }

    #[test]
    fn versions_share_until_updated() {
        let root = Context::default();
        let parent = root.with_patch(&patch("count", Some(ContextValue::Int(1))));
        let child = parent.with_patch(&ContextPatch::default());
        assert!(Arc::ptr_eq(
            parent.0.as_ref().unwrap(),
            child.0.as_ref().unwrap()
        ));
        let updated = child.with_patch(&patch("count", Some(ContextValue::Int(2))));
        assert_eq!(parent.metadata()["count"], ContextValue::Int(1));
        assert_eq!(child.metadata()["count"], ContextValue::Int(1));
        assert_eq!(updated.metadata()["count"], ContextValue::Int(2));
        assert!(root.is_empty());
    }

    #[test]
    fn composition_preserves_deletions_and_inherited_identity() {
        let parent = Context::default().with_patch(&ContextPatch {
            metadata: [("remove".into(), Some(ContextValue::Bool(true)))].into(),
            distinct_id: Some("parent".into()),
        });
        let mut changes = patch("count", Some(ContextValue::Int(1)));
        changes.compose(patch("remove", None));
        changes.compose(patch("count", Some(ContextValue::Int(2))));
        let child = parent.with_patch(&changes);
        assert!(!child.metadata().contains_key("remove"));
        assert_eq!(child.metadata()["count"], ContextValue::Int(2));
        assert_eq!(child.distinct_id(), Some("parent"));
        assert!(parent.metadata().contains_key("remove"));
        changes.compose(ContextPatch {
            distinct_id: Some("child".into()),
            ..ContextPatch::default()
        });
        assert_eq!(parent.with_patch(&changes).distinct_id(), Some("child"));
        assert_eq!(parent.distinct_id(), Some("parent"));
    }

    #[test]
    fn removing_the_last_key_restores_allocation_free_empty_context() {
        let root = Context::default();
        assert!(root.with_patch(&patch("missing", None)).is_empty());
        let nonempty = root.with_patch(&patch("last", Some(ContextValue::Bool(false))));
        assert!(nonempty.with_patch(&patch("last", None)).is_empty());
    }

    #[test]
    fn captured_version_can_cross_threads_without_observing_later_updates() {
        let parent = Context::default().with_patch(&patch("count", Some(ContextValue::Int(1))));
        let launched = parent.clone();
        let parent = parent.with_patch(&patch("count", Some(ContextValue::Int(2))));
        let child = std::thread::spawn(move || {
            assert_eq!(launched.metadata()["count"], ContextValue::Int(1));
            launched.with_patch(&patch("count", Some(ContextValue::Int(3))))
        })
        .join()
        .unwrap();
        assert_eq!(parent.metadata()["count"], ContextValue::Int(2));
        assert_eq!(child.metadata()["count"], ContextValue::Int(3));
    }
}
