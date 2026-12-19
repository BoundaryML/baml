use prost::Message;

use crate::error::CtypesError;

#[allow(unsafe_code)]
pub trait DecodeFromBuffer: Sized {
    unsafe fn from_c_buffer(buffer: *const u8, length: usize) -> Result<Self, CtypesError>;
}

#[allow(unsafe_code)]
impl<T: Message + Default> DecodeFromBuffer for T {
    unsafe fn from_c_buffer(buffer: *const u8, length: usize) -> Result<Self, CtypesError> {
        if buffer.is_null() {
            return Err(CtypesError::NullBuffer);
        }
        let slice = unsafe { std::slice::from_raw_parts(buffer, length) };
        T::decode(slice).map_err(CtypesError::from)
    }
}
