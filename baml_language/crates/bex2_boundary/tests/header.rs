//! `baml_lib.h` is written by hand. This test fails when it and the code
//! disagree: the exported functions (names, parameter and return types),
//! the layouts of `baml_lib_config`, `baml_lib_result` and `baml_lib_event`,
//! and the value of every `#define`.
//!
//! The C functions and records live in `src/abi.rs`, compiled only with the
//! `library` feature, so they are read from its source text (a deliberately
//! small parser for the shapes both files use); constants kept in other
//! modules are read through their Rust paths. No compiled program runs.

use std::collections::BTreeMap;

use bex2_boundary::{format, hostfn, library, sysops};

const HEADER: &str = include_str!("../baml_lib.h");
const ABI: &str = include_str!("../src/abi.rs");

/// Drops `/* ... */` and `// ...` comments.
fn strip_c_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        rest = rest[i + 2..]
            .split_once("*/")
            .map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out.lines()
        .map(|l| l.split_once("//").map_or(l, |(code, _)| code))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Drops `//` comments and `#[...]` attributes from Rust source.
fn strip_rust(src: &str) -> String {
    src.lines()
        .map(|l| l.split_once("//").map_or(l, |(code, _)| code))
        .filter(|l| !l.trim_start().starts_with("#["))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `const uint8_t *` and `const uint8_t*` are the same type.
fn norm_c(ty: &str) -> String {
    let ty = ty.split_whitespace().collect::<Vec<_>>().join(" ");
    ty.replace(" *", "*").replace("* ", "*")
}

/// The C spelling of a Rust FFI type, as the header writes it.
fn rust_to_c(ty: &str) -> String {
    let ty = ty.split_whitespace().collect::<Vec<_>>().join(" ");
    let (prefix, base) = if let Some(b) = ty.strip_prefix("*const ") {
        ("const ", b)
    } else if let Some(b) = ty.strip_prefix("*mut ") {
        ("", b)
    } else {
        return match ty.as_str() {
            "u8" => "uint8_t".into(),
            "i32" => "int32_t".into(),
            "u32" => "uint32_t".into(),
            "u64" => "uint64_t".into(),
            "usize" => "size_t".into(),
            "()" | "" => "void".into(),
            other => panic!("abi.rs: no C spelling for `{other}`"),
        };
    };
    let base = match base {
        "u8" => "uint8_t",
        "u32" => "uint32_t",
        "u64" => "uint64_t",
        "usize" => "size_t",
        "BamlLibConfig" => "baml_lib_config",
        "BamlLibResult" => "baml_lib_result",
        "BamlLibEvent" => "baml_lib_event",
        other => panic!("abi.rs: no C spelling for pointee `{other}`"),
    };
    format!("{prefix}{base}*")
}

/// A function's return type and its parameters as `(name, type)`.
type Sig = (String, Vec<(String, String)>);

fn header_functions() -> BTreeMap<String, Sig> {
    let src = strip_c_comments(HEADER);
    let mut out = BTreeMap::new();
    // A declaration ends at `;`; the ones we want contain `baml_lib_<name>(`.
    for decl in src.split(';') {
        let decl = decl.split_whitespace().collect::<Vec<_>>().join(" ");
        let Some(open) = decl.find("baml_lib_") else {
            continue;
        };
        let Some(paren) = decl[open..].find('(').map(|p| open + p) else {
            continue;
        };
        let name = &decl[open..paren];
        if name.contains(' ') || decl.contains("typedef") || decl.contains("#define") {
            continue;
        }
        // The return type is what precedes the name on its line.
        let before = decl[..open].rsplit(['}', '\n']).next().unwrap_or("");
        let ret = before
            .split_whitespace()
            .filter(|w| !w.starts_with('#') && *w != "extern" && *w != "\"C\"" && *w != "{")
            .collect::<Vec<_>>()
            .join(" ");
        let close = decl.rfind(')').expect("a closing parenthesis");
        let params_src = &decl[paren + 1..close];
        let params = if params_src.trim() == "void" {
            Vec::new()
        } else {
            params_src
                .split(',')
                .map(|p| {
                    let p = p.trim();
                    let split = p.rfind([' ', '*']).expect("a parameter name");
                    let (ty, name) = p.split_at(split + 1);
                    (name.trim().to_string(), norm_c(ty))
                })
                .collect()
        };
        out.insert(name.to_string(), (norm_c(&ret), params));
    }
    out
}

fn abi_functions() -> BTreeMap<String, Sig> {
    let src = strip_rust(ABI);
    let mut out = BTreeMap::new();
    for (i, _) in src.match_indices("extern \"C\" fn baml_lib_") {
        let rest = &src[i + "extern \"C\" fn ".len()..];
        let paren = rest.find('(').unwrap();
        let name = &rest[..paren];
        // The parameter list ends at the parenthesis that closes it.
        let mut depth = 0;
        let mut close = 0;
        for (j, ch) in rest[paren..].char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        close = paren + j;
                        break;
                    }
                }
                _ => {}
            }
        }
        let params = rest[paren + 1..close]
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (name, ty) = p.split_once(':').expect("`name: type`");
                (name.trim().to_string(), rust_to_c(ty))
            })
            .collect();
        let after = rest[close + 1..].trim_start();
        let ret = after
            .strip_prefix("->")
            .map_or("", |r| r.split('{').next().unwrap_or("").trim());
        out.insert(name.to_string(), (rust_to_c(ret), params));
    }
    out
}

/// `typedef struct { fields } name;` as `name -> [(field, type)]`.
fn header_records() -> BTreeMap<String, Vec<(String, String)>> {
    let src = strip_c_comments(HEADER);
    let mut out = BTreeMap::new();
    for (i, _) in src.match_indices("typedef struct") {
        let rest = &src[i..];
        let open = rest.find('{').unwrap();
        let close = rest.find('}').unwrap();
        let name = rest[close + 1..].split(';').next().unwrap().trim();
        let fields = rest[open + 1..close]
            .split(';')
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(|f| {
                let (ty, field) = f.rsplit_once(' ').expect("`type name`");
                (field.to_string(), norm_c(ty))
            })
            .collect();
        out.insert(name.to_string(), fields);
    }
    out
}

/// `#[repr(C)] pub struct Name { pub field: type, ... }` from abi.rs, keyed
/// by the C name.
fn abi_records() -> BTreeMap<String, Vec<(String, String)>> {
    let src = strip_rust(ABI);
    let mut out = BTreeMap::new();
    for (rust, c) in [
        ("BamlLibConfig", "baml_lib_config"),
        ("BamlLibResult", "baml_lib_result"),
        ("BamlLibEvent", "baml_lib_event"),
    ] {
        let start = src
            .find(&format!("pub struct {rust} {{"))
            .unwrap_or_else(|| panic!("abi.rs has no `pub struct {rust}`"));
        let body = &src[start..];
        let body = &body[body.find('{').unwrap() + 1..body.find('}').unwrap()];
        let fields = body
            .split(',')
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(|f| {
                let f = f.strip_prefix("pub ").unwrap_or(f);
                let (name, ty) = f.split_once(':').expect("`name: type`");
                (name.trim().to_string(), rust_to_c(ty))
            })
            .collect();
        out.insert(c.to_string(), fields);
    }
    out
}

/// Size of a record of these C field types under the C layout rules.
fn c_size(fields: &[(String, String)]) -> usize {
    let size_of = |ty: &str| -> usize {
        match ty {
            "uint32_t" | "int32_t" => 4,
            "uint64_t" | "size_t" => 8,
            t if t.ends_with('*') => 8,
            t => panic!("no size for `{t}`"),
        }
    };
    let mut off: usize = 0;
    let mut align: usize = 1;
    for (_, ty) in fields {
        let s = size_of(ty);
        off = off.div_ceil(s) * s + s;
        align = align.max(s);
    }
    off.div_ceil(align) * align
}

fn header_defines() -> BTreeMap<String, i64> {
    let mut out = BTreeMap::new();
    for line in HEADER.lines() {
        let Some(rest) = line.trim_start().strip_prefix("#define BAML_LIB_") else {
            continue;
        };
        let mut words = rest.split_whitespace();
        let (Some(name), Some(value)) = (words.next(), words.next()) else {
            continue;
        };
        if name == "H" {
            continue; // the include guard
        }
        let value = value.trim_start_matches('(').trim_end_matches(')');
        let value = value
            .strip_prefix("0x")
            .map_or_else(|| value.parse::<i64>(), |hex| i64::from_str_radix(hex, 16));
        let value = value.unwrap_or_else(|_| panic!("BAML_LIB_{name}: not a number"));
        out.insert(format!("BAML_LIB_{name}"), value);
    }
    out
}

/// The `pub const BAML_LIB_*: i32 = v;` constants of abi.rs.
fn abi_return_codes() -> BTreeMap<String, i64> {
    let src = strip_rust(ABI);
    let mut out = BTreeMap::new();
    for line in src.lines() {
        let Some(rest) = line.trim().strip_prefix("pub const BAML_LIB_") else {
            continue;
        };
        let (name, value) = rest.split_once(':').unwrap();
        let value = value
            .split('=')
            .nth(1)
            .unwrap()
            .trim()
            .trim_end_matches(';');
        out.insert(format!("BAML_LIB_{name}"), value.parse().unwrap());
    }
    out
}

#[test]
fn header_functions_match_abi() {
    let header = header_functions();
    let abi = abi_functions();
    assert!(abi.len() >= 15, "abi.rs parse found only {abi:?}");
    let names = |m: &BTreeMap<String, Sig>| m.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(&header), names(&abi), "exported functions");
    for (name, (ret, params)) in &abi {
        let (h_ret, h_params) = &header[name];
        assert_eq!(h_ret, ret, "{name}: return type (header vs abi.rs)");
        assert_eq!(h_params, params, "{name}: parameters (header vs abi.rs)");
    }
}

#[test]
fn header_records_match_abi() {
    let header = header_records();
    let abi = abi_records();
    assert_eq!(
        header.keys().collect::<Vec<_>>(),
        abi.keys().collect::<Vec<_>>(),
        "records"
    );
    for (name, fields) in &abi {
        assert_eq!(&header[name], fields, "{name}: fields (header vs abi.rs)");
    }
    // The sizes hosts rely on (the README states them).
    assert_eq!(c_size(&header["baml_lib_config"]), 40);
    assert_eq!(c_size(&header["baml_lib_result"]), 40);
    assert_eq!(c_size(&header["baml_lib_event"]), 40);
}

#[test]
fn header_constants_match_code() {
    use library::Status;
    let mut code: BTreeMap<String, i64> = abi_return_codes();
    for (name, value) in [
        ("BAML_LIB_RETURNED", Status::Returned as i64),
        ("BAML_LIB_THREW", Status::Threw as i64),
        ("BAML_LIB_PANICKED", Status::Panicked as i64),
        ("BAML_LIB_EXITED", Status::Exited as i64),
        ("BAML_LIB_CANCELLED", Status::Cancelled as i64),
        ("BAML_LIB_TIMED_OUT", Status::TimedOut as i64),
        ("BAML_LIB_REFUSED", Status::Refused as i64),
        ("BAML_LIB_TARGET_EXPORT", i64::from(library::TARGET_EXPORT)),
        (
            "BAML_LIB_TARGET_CALLABLE",
            i64::from(library::TARGET_CALLABLE),
        ),
        (
            "BAML_LIB_TARGET_OPTIONS",
            i64::from(library::TARGET_OPTIONS),
        ),
        (
            "BAML_LIB_OPTION_CANCEL_TOKENS",
            i64::from(library::OPTION_CANCEL_TOKENS),
        ),
        (
            "BAML_LIB_HANDLE_KIND_FUNCTION",
            i64::from(format::handle_kind::FUNCTION),
        ),
        (
            "BAML_LIB_HANDLE_KIND_FUTURE",
            i64::from(format::handle_kind::FUTURE),
        ),
        (
            "BAML_LIB_HANDLE_KIND_OBJECT",
            i64::from(format::handle_kind::OBJECT),
        ),
        (
            "BAML_LIB_HANDLE_KIND_INSTANCE",
            i64::from(format::handle_kind::INSTANCE),
        ),
        (
            "BAML_LIB_HANDLE_KIND_LIST",
            i64::from(format::handle_kind::LIST),
        ),
        (
            "BAML_LIB_HANDLE_KIND_MAP",
            i64::from(format::handle_kind::MAP),
        ),
        (
            "BAML_LIB_HANDLE_KIND_BYTES",
            i64::from(format::handle_kind::BYTES),
        ),
        (
            "BAML_LIB_HANDLE_KIND_STRING",
            i64::from(format::handle_kind::STRING),
        ),
        (
            "BAML_LIB_HANDLE_KIND_BIGINT",
            i64::from(format::handle_kind::BIGINT),
        ),
        (
            "BAML_LIB_HANDLE_KIND_TUPLE",
            i64::from(format::handle_kind::TUPLE),
        ),
        (
            "BAML_LIB_EVENT_FINISHED",
            i64::from(library::EVENT_FINISHED),
        ),
        (
            "BAML_LIB_EVENT_HOST_CALL",
            i64::from(library::EVENT_HOST_CALL),
        ),
        (
            "BAML_LIB_EVENT_HOST_FN_DROPPED",
            i64::from(library::EVENT_HOST_FN_DROPPED),
        ),
        (
            "BAML_LIB_EVENT_UNHANDLED",
            i64::from(library::EVENT_UNHANDLED),
        ),
        (
            "BAML_LIB_EVENT_HOST_VALUE_DROPPED",
            i64::from(library::EVENT_HOST_VALUE_DROPPED),
        ),
        ("BAML_LIB_EVENT_SYSOP", i64::from(library::EVENT_SYSOP)),
        (
            "BAML_LIB_SYSOP_POLICY_SET",
            i64::from(sysops::SYSOP_POLICY_SET),
        ),
        (
            "BAML_LIB_SYSOP_STATUS_DATA",
            i64::from(sysops::SYSOP_STATUS_DATA),
        ),
        (
            "BAML_LIB_SYSOP_STATUS_END",
            i64::from(sysops::SYSOP_STATUS_END),
        ),
        (
            "BAML_LIB_SYSOP_STATUS_ERROR",
            i64::from(sysops::SYSOP_STATUS_ERROR),
        ),
        (
            "BAML_LIB_SYSOP_STATUS_TIMEOUT",
            i64::from(sysops::SYSOP_STATUS_TIMEOUT),
        ),
        ("BAML_LIB_REPLY_RETURNED", i64::from(hostfn::REPLY_RETURNED)),
        ("BAML_LIB_REPLY_THREW", i64::from(hostfn::REPLY_THREW)),
        (
            "BAML_LIB_REPLY_HOST_ERROR",
            i64::from(hostfn::REPLY_HOST_ERROR),
        ),
        ("BAML_LIB_REPLY_PANIC", i64::from(hostfn::REPLY_PANIC)),
        ("BAML_LIB_SLOT_NULL", i64::from(format::slot_tag::NULL)),
        ("BAML_LIB_SLOT_BOOL", i64::from(format::slot_tag::BOOL)),
        ("BAML_LIB_SLOT_INT", i64::from(format::slot_tag::INT)),
        ("BAML_LIB_SLOT_FLOAT", i64::from(format::slot_tag::FLOAT)),
        ("BAML_LIB_SLOT_STRING", i64::from(format::slot_tag::STRING)),
        ("BAML_LIB_SLOT_BYTES", i64::from(format::slot_tag::BYTES)),
        ("BAML_LIB_SLOT_BIGINT", i64::from(format::slot_tag::BIGINT)),
        ("BAML_LIB_SLOT_ENUM", i64::from(format::slot_tag::ENUM)),
        (
            "BAML_LIB_SLOT_UNLISTED_ENUM",
            i64::from(format::slot_tag::UNLISTED_ENUM),
        ),
        ("BAML_LIB_SLOT_HANDLE", i64::from(format::slot_tag::HANDLE)),
        (
            "BAML_LIB_SLOT_REF_HANDLE",
            i64::from(format::slot_tag::REF_HANDLE),
        ),
        (
            "BAML_LIB_SLOT_HOST_FUNCTION",
            i64::from(format::slot_tag::HOST_FUNCTION),
        ),
        (
            "BAML_LIB_SLOT_HOST_VALUE",
            i64::from(format::slot_tag::HOST_VALUE),
        ),
        ("BAML_LIB_SLOT_TYPE", i64::from(format::slot_tag::TYPE)),
        (
            "BAML_LIB_SLOT_OMITTED",
            i64::from(format::slot_tag::OMITTED),
        ),
        (
            "BAML_LIB_SLOT_PANIC_RECORD",
            i64::from(format::slot_tag::PANIC_RECORD),
        ),
    ] {
        assert!(
            code.insert(name.to_string(), value).is_none(),
            "{name} twice"
        );
    }
    // Both directions: a constant only in the header, or only in the code,
    // fails here.
    assert_eq!(header_defines(), code, "#define values (header vs code)");
}

#[test]
fn parsers_see_what_they_should() {
    // Guards against a parser that silently finds nothing.
    assert!(header_functions().contains_key("baml_lib_call_sync"));
    assert_eq!(
        header_functions()["baml_lib_shutdown"],
        ("void".into(), vec![])
    );
    assert!(abi_functions().contains_key("baml_lib_instantiate"));
    assert!(header_defines().len() >= 30);
    assert_eq!(abi_return_codes()["BAML_LIB_ERR_INTERNAL"], -4);
}
