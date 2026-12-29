//! Shared by `build.rs` (producer) and `src/lib.rs` (consumer) so the
//! artifact header cannot drift between them.

/// Guards against a producer/consumer format mismatch *within* one build.
pub(crate) fn artifact_key() -> String {
    format!(
        "baml-tests-stdlib-prefix-v4:version={}:channel={}",
        baml_version::CANONICAL_VERSION,
        baml_version::CHANNEL,
    )
}
