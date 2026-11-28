//! Media values are instances of the `baml.media` classes, which keep their
//! content in five fields (`_url`, `_bytes`, `_base64`, `_mime_type`,
//! `_name`). Where Rust hands media to a host, a prompt or a capture, it reads
//! those fields into a [`MediaValue`]; where it builds media, it writes them.

use std::sync::Arc;

use baml_type::MediaKind;
use base64::Engine as _;
use bex_heap::TlabHolder;
use bex_vm_types::{Class, Instance, MediaContent, MediaValue, Object, Value};

/// The fields `baml.media.Media` requires, which hold a media value.
pub const FIELDS: [&str; 5] = ["_url", "_bytes", "_base64", "_mime_type", "_name"];

/// The one field a media instance is recorded with, as it was when its
/// content was a host value; recordings keep that shape.
pub const LEGACY_DATA_FIELD: &str = "_data";

/// The media an instance of a media class holds, or `None` when `class` is
/// not one. A URL wins over content, and content loaded from a URL is left
/// out, as a host or a capture has always seen it; base64 text wins over
/// bytes. A class outside `baml.media` takes the kind its MIME type names.
pub fn read_media(class: &Class, instance: &Instance) -> Option<Arc<MediaValue>> {
    let declared = class.media?;
    let field = |name: &str| {
        let slot = class.fields.iter().position(|field| field.name == name)?;
        let ptr = instance.fields.get(slot)?.load().as_object_ptr()?;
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
    let kind = match declared {
        MediaKind::Generic => mime_type
            .as_deref()
            .and_then(MediaKind::of_mime)
            .unwrap_or(MediaKind::Generic),
        kind => kind,
    };
    if let Some(url) = text("_url") {
        return Some(MediaValue::from_url(
            kind,
            url.as_str(),
            mime_type.as_deref(),
        ));
    }
    let base64 = text("_base64").unwrap_or_else(|| match field("_bytes") {
        Some(Object::Uint8Array(bytes)) => base64::engine::general_purpose::STANDARD
            .encode(&*bytes.lock())
            .into(),
        _ => bex_str::BexStr::empty(),
    });
    Some(Arc::new(MediaValue::new(
        kind,
        MediaContent::Base64 {
            base64_data: base64,
            name: text("_name").map(|name| name.as_str().to_owned()),
        },
        mime_type.map(|mime| mime.as_str().to_owned()),
    )))
}

/// A class's field names in declared order, read before allocating.
pub fn field_names(class: &Class) -> Vec<String> {
    class
        .fields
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
