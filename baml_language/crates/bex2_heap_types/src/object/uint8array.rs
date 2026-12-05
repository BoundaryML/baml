use crate::{ObjectHeader, ObjectLayout, ThinArc};

/// Mutable but not resizable
#[repr(C, align(16))]
pub struct BytesObject {
    pub(crate) header: ObjectHeader,
    pub len: u64,
    pub text: Option<ThinArc<[u8]>>,
}

impl BytesObject {
    pub const fn empty() -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::Bytes),
            len: 0,
            text: None,
        }
    }

    pub fn new(bytes: &[u8]) -> Self {
        if bytes.is_empty() {
            Self::empty()
        } else {
            Self {
                header: ObjectHeader::new(ObjectLayout::Bytes),
                len: bytes.len() as u64,
                text: Some(ThinArc::<[u8]>::from(bytes)),
            }
        }
    }

    pub fn as_slice(&self) -> &[u8] {
        self.text.as_deref().unwrap_or(&[])
    }

    pub fn as_mut_slice_unique(&mut self) -> Option<&mut [u8]> {
        match self.text.as_mut() {
            None => Some(&mut []),
            Some(arc) => ThinArc::get_mut(arc),
        }
    }
}
