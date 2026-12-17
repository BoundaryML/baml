//! Owned BAML syntax for generators without a source file or compiler session.
include!(concat!(env!("OUT_DIR"), "/syntax.rs"));
include!("ast.rs");

/// For standalone generators built with a different Rust toolchain.
pub const MODULE_SOURCE: &str = concat!(
    include_str!(concat!(env!("OUT_DIR"), "/syntax.rs")),
    include_str!("ast.rs")
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_grouping_under_binary_and_postfix_operators() {
        let v = Expr::var;
        let sum = v("a").binary("+", v("b"));
        assert_eq!(sum.binary("*", v("c")).to_string(), "(a + b) * c");
        let diff = v("a").binary("-", v("b").binary("-", v("c")));
        assert_eq!(
            diff.method("abs", vec![]).to_string(),
            "(a - (b - c)).abs()"
        );
        assert_eq!(
            v("x")
                .binary("??", v("xs"))
                .index(Expr::Integer(0))
                .to_string(),
            "(x ?? xs)[0]"
        );
    }

    #[test]
    fn escapes_reserved_names_without_colliding_with_user_names() {
        let escaped = Expr::var("class").to_string();
        assert_ne!(escaped, "class");
        assert_ne!(escaped, Expr::var(&escaped).to_string());
        assert_eq!(Expr::var("prompt").to_string(), "prompt");
        assert_eq!(Expr::String("a\n\"b\\".into()).to_string(), r#""a\n\"b\\""#);
    }
}
