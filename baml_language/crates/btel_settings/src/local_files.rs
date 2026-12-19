use std::num::NonZeroUsize;

pub const RECORDINGS_DIRECTORY: &str = ".baml/btel/recordings";

pub const QUEUE_FILES: NonZeroUsize = NonZeroUsize::new(8).unwrap();

#[derive(Clone, Copy, Debug)]
pub struct LocalDeliveryConfig {
    pub queue_files: NonZeroUsize,
}
impl Default for LocalDeliveryConfig {
    fn default() -> Self {
        Self {
            queue_files: QUEUE_FILES,
        }
    }
}

pub const CAS_DIRECTORY: &str = ".baml/btel/cas";
pub const CAS_WRITE_BUFFER_BYTES: usize = 64 * 1024;
pub const KNOWN_BLOB_IDS: usize = 65_536;
