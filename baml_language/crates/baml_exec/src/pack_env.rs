use btel_settings::artifact::PACK_ENVVAR_FIELDS;

const FIXED: &[&str] = &["BOUNDARY_API_URL", crate::CONTEXT_ENV, "BAML_HOME"];

pub(crate) fn taken_names<'a>(manifest: &'a toml::Value, own: &[&str]) -> Vec<&'a str> {
    let build_names = manifest
        .get("build")
        .and_then(|t| t.get("env_var_names"))
        .and_then(toml::Value::as_table);
    let telemetry_names = manifest
        .get("telemetry")
        .and_then(|t| t.get("build"))
        .and_then(|t| t.get("env_var_names"))
        .and_then(toml::Value::as_table);
    let others = PACK_ENVVAR_FIELDS
        .iter()
        .copied()
        .filter(|key| !own.contains(key));
    let renamed = others.clone().filter_map(|key| {
        build_names
            .and_then(|t| t.get(key))
            .or_else(|| telemetry_names.and_then(|t| t.get(key)))
            .and_then(toml::Value::as_str)
    });
    others.chain(FIXED.iter().copied()).chain(renamed).collect()
}

pub(crate) fn valid_env_var(value: &str) -> bool {
    let mut bytes = value.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_'))
        && bytes.all(|byte| matches!(byte, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_'))
}
