use std::sync::Arc;

use baml_pkg_io::{
    AsyncBaml, BamlStr, Handle, Throws, impls,
    root::{IoError, KvRecord},
};
use serde::{Deserialize, Serialize};
use tempfile::TempDir;

/// A folder of JSON files, which is deleted with the last reference to it.
pub struct FileStore {
    folder: TempDir,
}

#[derive(Serialize, Deserialize)]
struct Record {
    key: String,
    value: String,
    checksum: String,
}

fn file_name(key: &str) -> Result<String, IoError> {
    let is_safe = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if key.is_empty() || !key.chars().all(is_safe) {
        return Err(IoError::new(format!("`{key}` is not a valid key")));
    }
    Ok(format!("{key}.json"))
}

impl impls::root::FileStore for FileStore {
    fn open_temp(prefix: BamlStr) -> Result<Arc<Self>, Throws<IoError>> {
        let folder = TempDir::with_prefix(&*prefix).map_err(IoError::from_display)?;
        Ok(Arc::new(Self { folder }))
    }

    async fn write_record<'s>(
        self: Arc<Self>,
        baml: &mut AsyncBaml<'s>,
        record: Handle<'s, KvRecord>,
    ) -> Result<i64, Throws<IoError>> {
        let record = baml
            .access(|baml| {
                let record = baml.get(&record);
                Record {
                    key: record.key().to_string(),
                    value: record.value().to_string(),
                    checksum: record.checksum().to_string(),
                }
            })
            .await;
        let path = self.folder.path().join(file_name(&record.key)?);
        let json = serde_json::to_vec(&record).map_err(IoError::from_display)?;
        let bytes = json.len();
        baml.tokio_spawn(tokio::fs::write(path, json))
            .await
            .map_err(IoError::from_display)?;
        Ok(bytes as i64)
    }

    async fn read_record(
        self: Arc<Self>,
        baml: &mut AsyncBaml<'_>,
        key: BamlStr,
    ) -> Result<KvRecord, Throws<IoError>> {
        let path = self.folder.path().join(file_name(&key)?);
        let json = baml
            .tokio_spawn(tokio::fs::read(path))
            .await
            .map_err(IoError::from_display)?;
        let record: Record = serde_json::from_slice(&json).map_err(IoError::from_display)?;
        Ok(KvRecord {
            key: record.key.into(),
            value: record.value.into(),
            checksum: record.checksum.into(),
        })
    }
}
