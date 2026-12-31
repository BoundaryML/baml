use proc_macro2::{Ident, Span};

const NON_RAW_KEYWORDS: &[&str] = &["self", "Self", "super", "crate"];

const RAW_KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "do", "dyn",
    "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl", "in", "let",
    "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref", "return",
    "static", "struct", "trait", "true", "try", "type", "typeof", "unsafe", "unsized", "use",
    "virtual", "where", "while", "yield",
];

pub(crate) fn rust_ident(raw: &str) -> Ident {
    if raw.is_empty() {
        return Ident::new("_empty", Span::call_site());
    }
    if NON_RAW_KEYWORDS.contains(&raw) {
        return Ident::new(&format!("{raw}_"), Span::call_site());
    }
    if RAW_KEYWORDS.contains(&raw) {
        return Ident::new_raw(raw, Span::call_site());
    }
    let mut sanitized = String::with_capacity(raw.len());
    for (idx, ch) in raw.chars().enumerate() {
        if idx == 0 {
            if ch.is_ascii_alphabetic() || ch == '_' {
                sanitized.push(ch);
            } else {
                sanitized.push('_');
                if ch.is_ascii_digit() {
                    sanitized.push(ch);
                }
            }
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            sanitized.push(ch);
        } else {
            sanitized.push('_');
        }
    }
    if NON_RAW_KEYWORDS.contains(&sanitized.as_str()) {
        Ident::new(&format!("{sanitized}_"), Span::call_site())
    } else if RAW_KEYWORDS.contains(&sanitized.as_str()) {
        Ident::new_raw(&sanitized, Span::call_site())
    } else {
        Ident::new(&sanitized, Span::call_site())
    }
}

pub(crate) fn to_pascal_case(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut capitalize_next = true;
    for ch in raw.chars() {
        if ch == '_' || ch == '-' || !ch.is_ascii_alphanumeric() {
            capitalize_next = true;
        } else if capitalize_next {
            out.push(ch.to_ascii_uppercase());
            capitalize_next = false;
        } else {
            out.push(ch);
        }
    }
    if out.is_empty() {
        "Item".to_string()
    } else if out.as_bytes()[0].is_ascii_digit() {
        format!("T{out}")
    } else {
        out
    }
}

pub(crate) fn cargo_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || out.as_bytes()[0].is_ascii_digit() {
        format!("pkg_{out}")
    } else {
        out
    }
}

pub(crate) fn format_rust(tokens: &proc_macro2::TokenStream) -> String {
    let code = tokens.to_string();
    let file = syn::parse_file(&code).unwrap_or_else(|err| {
        panic!("baml_rust_workspace generated unparseable Rust: {err}\n---\n{code}")
    });
    prettyplease::unparse(&file)
}
