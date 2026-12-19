pub fn embedded_bytecode_base64(bytecode: &[u8]) -> String {
    if bytecode.is_empty() {
        return String::new();
    }
    baml_artifact::encode_embedded(bytecode)
}
