use std::sync::Arc;

use bex_project::{ConcreteMediaKind, MediaValue};
use bridge_ctypes::{
    CffiHandleTableEntry, HANDLE_TABLE, TableKey,
    baml_bridge::cffi::{BamlHandleType, MediaTypeEnum},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HandleParts {
    pub key: u64,
    pub handle_type: i32,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum HandleError {
    #[error("invalid handle")]
    InvalidHandle,
    #[error("handle type mismatch")]
    TypeMismatch,
    #[error("unsupported handle type")]
    UnsupportedHandleType,
    #[error("{0}")]
    InvalidInput(String),
}

fn insert_entry(entry: CffiHandleTableEntry) -> HandleParts {
    let handle_type = entry.handle_type() as i32;
    let key = HANDLE_TABLE.insert(entry).get();
    HandleParts { key, handle_type }
}

fn table_key(key: u64) -> Result<TableKey, HandleError> {
    TableKey::new(key).ok_or(HandleError::InvalidHandle)
}

fn validate_input(value: &str, field: &str) -> Result<(), HandleError> {
    if value.contains('\0') {
        return Err(HandleError::InvalidInput(format!(
            "{field} contains an embedded NUL byte"
        )));
    }
    Ok(())
}

fn validate_media_input(source: &str, mime_type: Option<&str>) -> Result<(), HandleError> {
    validate_input(source, "media source")?;
    if let Some(mime_type) = mime_type {
        validate_input(mime_type, "media MIME type")?;
    }
    Ok(())
}

fn resolve_media(key: u64, handle_type: i32) -> Result<Arc<MediaValue>, HandleError> {
    let entry = HANDLE_TABLE
        .resolve(table_key(key)?)
        .ok_or(HandleError::InvalidHandle)?;

    if handle_type != BamlHandleType::HandleUnspecified as i32
        && handle_type != entry.handle_type() as i32
    {
        return Err(HandleError::TypeMismatch);
    }

    match &*entry {
        CffiHandleTableEntry::Adt(bridge_ctypes::TableAdt::Media(media)) => Ok(media.clone()),
        _ => Err(HandleError::UnsupportedHandleType),
    }
}

pub fn clone_handle(key: u64) -> Result<u64, HandleError> {
    HANDLE_TABLE
        .clone_handle(table_key(key)?)
        .map(TableKey::get)
        .ok_or(HandleError::InvalidHandle)
}

pub fn release_handle(key: u64) -> Result<(), HandleError> {
    if HANDLE_TABLE.release(table_key(key)?) {
        Ok(())
    } else {
        Err(HandleError::InvalidHandle)
    }
}

pub fn live_handle_count() -> usize {
    HANDLE_TABLE.len()
}

pub fn handle_refcount(key: u64) -> Option<u64> {
    HANDLE_TABLE.refcount(TableKey::new(key)?)
}

pub fn seed_media_handle() -> HandleParts {
    insert_entry(CffiHandleTableEntry::Adt(bridge_ctypes::TableAdt::Media(
        MediaValue::from_url(ConcreteMediaKind::Image, "https://example.com/", None),
    )))
}

struct SeedHeap;

impl bex_project::WeakHeapRef for SeedHeap {
    fn release_handle(&self, _slab_key: usize) {}

    fn resolve_handle_ptr(&self, _slab_key: usize) -> Option<bex_project::HeapPtr> {
        None
    }
}

static SEED_HEAP: std::sync::LazyLock<Arc<dyn bex_project::WeakHeapRef>> =
    std::sync::LazyLock::new(|| Arc::new(SeedHeap));

pub fn seed_heap_handle(slab_key: u64) -> HandleParts {
    insert_entry(CffiHandleTableEntry::BexHeapHandle(
        bex_project::Handle::new(slab_key as usize, Arc::clone(&SEED_HEAP)),
    ))
}

pub fn media_from_url(
    kind: ConcreteMediaKind,
    url: &str,
    mime_type: Option<&str>,
) -> Result<HandleParts, HandleError> {
    validate_media_input(url, mime_type)?;
    let mime_type = match (kind, mime_type) {
        (ConcreteMediaKind::Pdf, None) => Some("application/pdf"),
        (_, mime_type) => mime_type,
    };
    Ok(insert_entry(CffiHandleTableEntry::Adt(
        bridge_ctypes::TableAdt::Media(MediaValue::from_url(kind, url, mime_type)),
    )))
}

pub fn media_from_file_content(
    kind: ConcreteMediaKind,
    file: &str,
    base64: &str,
    mime_type: Option<&str>,
) -> Result<HandleParts, HandleError> {
    validate_media_input(file, mime_type)?;
    validate_input(base64, "base64")?;
    Ok(insert_entry(CffiHandleTableEntry::Adt(
        bridge_ctypes::TableAdt::Media(MediaValue::from_file_content(
            kind,
            file,
            base64.into(),
            mime_type,
        )),
    )))
}

pub fn media_from_base64(
    kind: ConcreteMediaKind,
    base64: &str,
    mime_type: Option<&str>,
) -> Result<HandleParts, HandleError> {
    validate_media_input(base64, mime_type)?;
    Ok(insert_entry(CffiHandleTableEntry::Adt(
        bridge_ctypes::TableAdt::Media(MediaValue::from_base64(kind, base64.into(), mime_type)),
    )))
}

pub fn media_url(key: u64, handle_type: i32) -> Result<Option<String>, HandleError> {
    Ok(resolve_media(key, handle_type)?.url())
}

pub fn media_file(key: u64, handle_type: i32) -> Result<Option<String>, HandleError> {
    resolve_media(key, handle_type)?;
    Ok(None)
}

pub fn media_base64(key: u64, handle_type: i32) -> Result<String, HandleError> {
    Ok(resolve_media(key, handle_type)?
        .base64()
        .as_str()
        .to_owned())
}

pub fn media_mime_type(key: u64, handle_type: i32) -> Result<Option<String>, HandleError> {
    Ok(resolve_media(key, handle_type)?.mime_type())
}

pub fn media_name(key: u64, handle_type: i32) -> Result<Option<String>, HandleError> {
    Ok(resolve_media(key, handle_type)?.name())
}

pub fn media_kind_from_proto(media_kind: i32) -> Option<ConcreteMediaKind> {
    match MediaTypeEnum::try_from(media_kind).ok()? {
        MediaTypeEnum::Image => Some(ConcreteMediaKind::Image),
        MediaTypeEnum::Audio => Some(ConcreteMediaKind::Audio),
        MediaTypeEnum::Pdf => Some(ConcreteMediaKind::Pdf),
        MediaTypeEnum::Video => Some(ConcreteMediaKind::Video),
        MediaTypeEnum::MediaTypeUnspecified => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_media_source_and_mime_type() {
        assert_eq!(validate_media_input("payload", Some("image/png")), Ok(()));
        assert_eq!(
            validate_media_input("bad\0payload", None),
            Err(HandleError::InvalidInput(
                "media source contains an embedded NUL byte".to_string()
            ))
        );
        assert_eq!(
            validate_media_input("payload", Some("bad\0mime")),
            Err(HandleError::InvalidInput(
                "media MIME type contains an embedded NUL byte".to_string()
            ))
        );
    }

    #[test]
    fn resolve_media_rejects_type_mismatch() {
        let parts = media_from_url(
            ConcreteMediaKind::Image,
            "https://example.com/image.png",
            None,
        )
        .expect("media handle should be created");

        assert_eq!(
            resolve_media(parts.key, BamlHandleType::AdtMediaAudio as i32),
            Err(HandleError::TypeMismatch)
        );
        release_handle(parts.key).expect("media handle should be released");
    }

    #[test]
    fn resolve_media_rejects_unsupported_handle_type() {
        let parts = insert_entry(CffiHandleTableEntry::Adt(
            bridge_ctypes::TableAdt::PromptAst(std::sync::Arc::new(
                bex_project::PromptAst::Simple(std::sync::Arc::new(
                    bex_project::PromptAstSimple::String("hi".into()),
                )),
            )),
        ));

        assert_eq!(
            resolve_media(parts.key, parts.handle_type),
            Err(HandleError::UnsupportedHandleType)
        );
        release_handle(parts.key).expect("the row should be released");
    }

    #[test]
    fn clone_and_release_reject_invalid_handles() {
        assert_eq!(clone_handle(u64::MAX), Err(HandleError::InvalidHandle));
        assert_eq!(release_handle(u64::MAX), Err(HandleError::InvalidHandle));
    }
}

#[cfg(test)]
mod media_kind_tests {
    use super::*;
    #[test]
    fn protocol_kinds_are_concrete_and_reject_unspecified_reserved_and_unknown() {
        for (proto, kind) in [
            (MediaTypeEnum::Image, ConcreteMediaKind::Image),
            (MediaTypeEnum::Audio, ConcreteMediaKind::Audio),
            (MediaTypeEnum::Pdf, ConcreteMediaKind::Pdf),
            (MediaTypeEnum::Video, ConcreteMediaKind::Video),
        ] {
            assert_eq!(media_kind_from_proto(proto as i32), Some(kind));
        }
        for value in [MediaTypeEnum::MediaTypeUnspecified as i32, 5, -1, i32::MAX] {
            assert_eq!(media_kind_from_proto(value), None);
        }
    }
}
