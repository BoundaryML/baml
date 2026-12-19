use std::collections::BTreeMap;

const ARTIFACT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stdlib_interfaces.borsh"));

pub(crate) struct PrecompiledStdlib {
    pub interfaces: BTreeMap<String, Vec<u8>>,
}

pub(crate) fn load() -> Result<PrecompiledStdlib, String> {
    let (key, interfaces): (String, BTreeMap<String, Vec<u8>>) = borsh::from_slice(ARTIFACT)
        .map_err(|error| format!("decode compiler-built stdlib artifact: {error}"))?;
    let expected_key = crate::precompiled_stdlib_config::artifact_key();
    if key != expected_key {
        return Err(format!(
            "compiler-built stdlib artifact key mismatch: expected `{expected_key}`, got `{key}`"
        ));
    }
    Ok(PrecompiledStdlib { interfaces })
}
