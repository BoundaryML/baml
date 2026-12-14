//! Media values are instances of classes that implement `baml.media.Media`,
//! which keep their content in five fields (`_url`, `_bytes`, `_base64`,
//! `_mime_type`, `_name`). Where Rust hands media to a host, a prompt or a
//! capture, it reads those fields into a [`MediaValue`]; where it builds
//! media, it writes them.

use std::sync::Arc;

use baml_type::ConcreteMediaKind;
use base64::Engine as _;
use bex_heap::TlabHolder;
use bex_vm_types::{Class, InstanceRef, MediaContent, MediaValue, Object, Value};

/// The one field a media instance is recorded with, as it was when its
/// content was a host value; recordings keep that shape.
pub const LEGACY_DATA_FIELD: &str = "_data";

/// The media `instance` holds, or `None` when it is not media: its class
/// does not implement `baml.media.Media`, or is a class outside `baml.media`
/// whose MIME type names no kind. A URL wins over content, and content
/// loaded from a URL is left out, as a host or a capture has always seen it;
/// base64 text wins over bytes.
pub fn read_media(instance: InstanceRef) -> Option<Arc<MediaValue>> {
    read_media_within(instance, usize::MAX).and_then(Result::ok)
}

/// Content held as bytes whose base64 text is longer than a reader takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverLimit;

/// [`read_media`] for a reader that takes at most `max_text_bytes` of base64
/// text: content held as bytes that encode to more is not encoded.
pub fn read_media_within(
    instance: InstanceRef,
    max_text_bytes: usize,
) -> Option<Result<Arc<MediaValue>, OverLimit>> {
    let class = instance.class_object();
    let declared = class.media?;
    let fields = class.instance_fields();
    let field = |name: &str| {
        let slot = fields.iter().position(|field| field.name == name)?;
        let ptr = instance.load(slot).as_value()?.as_object_ptr()?;
        // SAFETY: the instance's fields live under the caller's heap permit.
        #[allow(unsafe_code)]
        let object = unsafe { ptr.get() };
        Some(object)
    };
    let text = |name: &str| match field(name) {
        Some(Object::String(text)) => Some(text.clone()),
        _ => None,
    };
    let mime_type = text("_mime_type");
    let mime = mime_type.as_ref().map(bex_str::BexStr::as_str);
    let kind = declared
        .concrete()
        .or_else(|| ConcreteMediaKind::of_mime(mime?))?;
    if let Some(url) = text("_url") {
        return Some(Ok(MediaValue::from_url(kind, url.as_str(), mime)));
    }
    let base64 = match (text("_base64"), field("_bytes")) {
        (Some(text), _) => text,
        (None, Some(Object::Uint8Array(bytes))) => {
            let bytes = bytes.lock();
            if base64::encoded_len(bytes.len(), true).is_none_or(|len| len > max_text_bytes) {
                return Some(Err(OverLimit));
            }
            base64::engine::general_purpose::STANDARD
                .encode(&*bytes)
                .into()
        }
        (None, _) => bex_str::BexStr::empty(),
    };
    Some(Ok(Arc::new(MediaValue::new(
        kind,
        MediaContent::Base64 {
            base64_data: base64,
            name: text("_name").map(|name| name.as_str().to_owned()),
        },
        mime.map(str::to_owned),
    ))))
}

/// A class's field names in declared order, read before allocating.
pub fn field_names(class: &Class) -> Vec<String> {
    class
        .declared_fields()
        .iter()
        .map(|field| field.name.clone())
        .collect()
}

/// The field values, in the order of `names` (a media class's fields, from
/// [`field_names`]), of an instance that holds `media`. A field media does not
/// fill is `null`.
pub fn media_fields(
    names: &[String],
    media: &MediaValue,
    alloc: &mut impl TlabHolder,
) -> Vec<Value> {
    let (url, base64, file_name) = media.read_content(|content| match content {
        MediaContent::Url { url, base64_data } => (Some(url.clone()), base64_data.clone(), None),
        MediaContent::Base64 { base64_data, name } => {
            (None, Some(base64_data.clone()), name.clone())
        }
    });
    let mime_type = media.mime_type();
    names
        .iter()
        .map(|field| {
            let text: Option<bex_str::BexStr> = match field.as_str() {
                "_url" => url.clone().map(Into::into),
                "_base64" => base64.clone(),
                "_mime_type" => mime_type.clone().map(Into::into),
                "_name" => file_name.clone().map(Into::into),
                _ => None,
            };
            text.map_or(Value::NULL, |text| Value::object(alloc.alloc_string(text)))
        })
        .collect()
}
