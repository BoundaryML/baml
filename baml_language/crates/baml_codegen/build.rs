use std::{env, fs, path::PathBuf};

use baml_syntax::{
    ops::{AssignOp, BinaryOp},
    token::TokenKind,
};

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    let keywords: Vec<_> = TokenKind::ALL
        .iter()
        .filter(|k| k.is_keyword())
        .map(|k| k.describe())
        .collect();
    let binary: Vec<_> = BinaryOp::ALL
        .iter()
        .map(|op| (op.spelling(), op.binding_power()))
        .collect();
    let assign: Vec<_> = AssignOp::ALL.iter().map(|op| op.spelling()).collect();
    let dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    fs::write(
        dir.join("syntax.rs"),
        format!(
            "const KEYWORDS: &[&str] = &{keywords:?};\nconst BINARY: &[(&str, (u8,u8))] = &{binary:?};\nconst ASSIGN: &[&str] = &{assign:?};\n"
        ),
    )
}
