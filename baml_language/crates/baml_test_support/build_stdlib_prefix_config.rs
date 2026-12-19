pub(crate) const OPT_LEVELS: [u8; 3] = [0, 1, 2];

pub(crate) fn artifact_key(opt: u8) -> String {
    assert!(
        OPT_LEVELS.contains(&opt),
        "unsupported optimization level {opt}"
    );
    format!(
        "baml-tests-stdlib-prefix-v3:version={}:channel={}:opt={opt}",
        baml_version::CANONICAL_VERSION,
        baml_version::CHANNEL,
    )
}
