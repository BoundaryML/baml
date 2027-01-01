//! The load-time check of an SDK against a library.
//!
//! The SDK ships a shape string per function and per type (see
//! `sdkgen_rust/src/native.rs`, `write_shape`). Here they are parsed and
//! compared structurally with the library's `describe`. Both sides list a
//! union flat (format 3: members inlined through aliases and optionals,
//! duplicates dropped, null hoisted to one presence byte), so the two must
//! be equal. Anything else is a mismatch: the function or type is never
//! used, and a call or decode that reaches it fails with the reason.

use super::{library::Linked, value::DescribedTy};

/// A type as the SDK spells it in a shape string.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ShapeTy {
    Int,
    Float,
    Bool,
    Null,
    String,
    Bytes,
    BigInt,
    Unknown,
    /// A literal, as spelled (`"red"`, `7`, `true`).
    Literal(String),
    /// A class or enum, by qualified name.
    Named(String),
    Optional(Box<ShapeTy>),
    List(Box<ShapeTy>),
    Map(Box<ShapeTy>, Box<ShapeTy>),
    Tuple(Vec<ShapeTy>),
    Union(Vec<ShapeTy>),
    /// `baml.host.Value`.
    HostValue,
    /// A function type: parameter types, result, throws (`never`,
    /// `unknown` for one written without a `throws` clause, or a type).
    Function(Vec<ShapeTy>, Box<ShapeTy>, Box<ShapeTy>),
    /// A future type: result type, throws type.
    Future(Box<ShapeTy>, Box<ShapeTy>),
    /// `never` (a function type's throws).
    Never,
    /// `$i`: the i-th type parameter of the enclosing generic function or
    /// class.
    Param(u32),
    /// `$i.Item`: an associated type of the i-th type parameter (`T.Item`
    /// with `T extends Source`), which the library's template describes as
    /// `erased`: each instance describes its own type.
    Projection(u32, String),
    /// `@Name<A, B>`: an instantiated generic class.
    Generic(String, Vec<ShapeTy>),
}

/// A parsed type shape: a class's fields, an enum's variants, or an opaque
/// class (it crosses as a handle; nothing of it is read).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TypeShape {
    Class(Vec<(String, ShapeTy)>),
    Enum(Vec<String>),
    Interface(Vec<(String, ShapeTy)>),
    Opaque,
}

/// A parsed function shape.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FunctionShape {
    /// (name, has default, type)
    pub(crate) params: Vec<(String, bool, ShapeTy)>,
    pub(crate) returns: ShapeTy,
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            s: s.as_bytes(),
            i: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, lit: &str) -> bool {
        if self.s[self.i..].starts_with(lit.as_bytes()) {
            self.i += lit.len();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, lit: &str) -> Option<()> {
        self.eat(lit).then_some(())
    }

    fn word(&mut self) -> &'a str {
        let start = self.i;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == b'_' || c == b'.' || c == b'$' || c == b'@' {
                self.i += 1;
            } else {
                break;
            }
        }
        std::str::from_utf8(&self.s[start..self.i]).unwrap_or("")
    }

    /// A literal as spelled: a Rust-`Debug` string (quotes included), or a
    /// number or bool up to the next delimiter.
    fn literal(&mut self) -> Option<String> {
        let start = self.i;
        if self.peek() == Some(b'"') {
            self.i += 1;
            while let Some(c) = self.peek() {
                self.i += 1;
                match c {
                    b'\\' => self.i += 1,
                    b'"' => break,
                    _ => {}
                }
            }
        } else {
            while let Some(c) = self.peek() {
                if b",|>)?[]}^".contains(&c) {
                    break;
                }
                self.i += 1;
            }
        }
        std::str::from_utf8(self.s.get(start..self.i)?)
            .ok()
            .map(str::to_string)
    }

    fn ty(&mut self) -> Option<ShapeTy> {
        let mut t = self.base()?;
        loop {
            if self.eat("?") {
                t = ShapeTy::Optional(Box::new(t));
            } else if self.eat("[]") {
                t = ShapeTy::List(Box::new(t));
            } else {
                return Some(t);
            }
        }
    }

    fn list(&mut self, sep: &str, close: &str) -> Option<Vec<ShapeTy>> {
        let mut items = Vec::new();
        if self.eat(close) {
            return Some(items);
        }
        loop {
            items.push(self.ty()?);
            if self.eat(close) {
                return Some(items);
            }
            self.expect(sep)?;
        }
    }

    fn base(&mut self) -> Option<ShapeTy> {
        if self.eat("<") {
            return self.list("|", ">").map(ShapeTy::Union);
        }
        if self.eat("(") {
            return self.list(",", ")").map(ShapeTy::Tuple);
        }
        if self.eat("map<") {
            let k = self.ty()?;
            self.expect(",")?;
            let v = self.ty()?;
            self.expect(">")?;
            return Some(ShapeTy::Map(Box::new(k), Box::new(v)));
        }
        if self.eat("lit:") {
            return self.literal().map(ShapeTy::Literal);
        }
        if self.eat("future(") {
            let of = self.ty()?;
            self.expect(")^{")?;
            let throws = self.ty()?;
            self.expect("}")?;
            return Some(ShapeTy::Future(Box::new(of), Box::new(throws)));
        }
        if self.eat("fn(") {
            let params = self.list(",", ")")?;
            self.expect("->")?;
            let returns = self.ty()?;
            // The throws type is delimited with `^{...}` so suffixes on it
            // (`fn()->int^{string[]}`, `fn()->int^{string?}`) stay distinct
            // from suffixes on the function itself (`fn()->int^{never}?`).
            self.expect("^{")?;
            let throws = self.ty()?;
            self.expect("}")?;
            return Some(ShapeTy::Function(
                params,
                Box::new(returns),
                Box::new(throws),
            ));
        }
        if self.eat("@") {
            let name = self.word().to_string();
            if self.eat("<") {
                return self.list(",", ">").map(|args| ShapeTy::Generic(name, args));
            }
            return Some(ShapeTy::Named(name));
        }
        if self.eat("$") {
            let word = self.word();
            return match word.split_once('.') {
                Some((i, member)) => i
                    .parse()
                    .ok()
                    .map(|i| ShapeTy::Projection(i, member.to_string())),
                None => word.parse().ok().map(ShapeTy::Param),
            };
        }
        Some(match self.word() {
            "int" => ShapeTy::Int,
            "float" => ShapeTy::Float,
            "bool" => ShapeTy::Bool,
            "null" => ShapeTy::Null,
            "string" => ShapeTy::String,
            "bytes" => ShapeTy::Bytes,
            "bigint" => ShapeTy::BigInt,
            "unknown" => ShapeTy::Unknown,
            "hostvalue" => ShapeTy::HostValue,
            "never" => ShapeTy::Never,
            _ => return None,
        })
    }

    fn done(&self) -> bool {
        self.i == self.s.len()
    }
}

/// One type, as a shape spells it.
#[allow(dead_code)]
pub(crate) fn parse_ty(shape: &str) -> Option<ShapeTy> {
    let mut p = Parser::new(shape);
    let ty = p.ty()?;
    p.done().then_some(ty)
}

pub(crate) fn parse_function(shape: &str) -> Option<FunctionShape> {
    let mut p = Parser::new(shape);
    p.expect("(")?;
    let mut params = Vec::new();
    if !p.eat(")") {
        loop {
            let has_default = p.eat("?");
            let name = p.word().to_string();
            p.expect(":")?;
            params.push((name, has_default, p.ty()?));
            if p.eat(")") {
                break;
            }
            p.expect(",")?;
        }
    }
    p.expect("->")?;
    let returns = p.ty()?;
    p.done().then_some(FunctionShape { params, returns })
}

pub(crate) fn parse_type(shape: &str) -> Option<TypeShape> {
    if shape == "!opaque" {
        return Some(TypeShape::Opaque);
    }
    let mut p = Parser::new(shape);
    if p.eat("#(") {
        let mut variants = Vec::new();
        if !p.eat(")") {
            loop {
                variants.push(p.word().to_string());
                if p.eat(")") {
                    break;
                }
                p.expect(",")?;
            }
        }
        return p.done().then_some(TypeShape::Enum(variants));
    }
    if p.eat("interface{") {
        let mut fields = Vec::new();
        if !p.eat("}") {
            loop {
                let name = p.word().to_string();
                p.expect(":")?;
                fields.push((name, p.ty()?));
                if p.eat("}") {
                    break;
                }
                p.expect(",")?;
            }
        }
        return p.done().then_some(TypeShape::Interface(fields));
    }
    p.expect("{")?;
    let mut fields = Vec::new();
    if !p.eat("}") {
        loop {
            let name = p.word().to_string();
            p.expect(":")?;
            fields.push((name, p.ty()?));
            if p.eat("}") {
                break;
            }
            p.expect(",")?;
        }
    }
    p.done().then_some(TypeShape::Class(fields))
}

/// Whether the library type `lib` is the SDK's `sdk`. Classes and enums
/// match by name here; their bodies are checked per type.
pub(crate) fn same(lib: &DescribedTy, sdk: &ShapeTy, linked: &Linked) -> bool {
    use DescribedTy as L;
    use ShapeTy as S;
    if let L::Alias { body, .. } = lib {
        return same(body, sdk, linked);
    }
    match (lib, sdk) {
        (L::Int, S::Int)
        | (L::Float, S::Float)
        | (L::Bool, S::Bool)
        | (L::Null, S::Null)
        | (L::String, S::String)
        | (L::Bytes, S::Bytes)
        | (L::BigInt, S::BigInt)
        | (L::HostValue, S::HostValue)
        | (L::Dynamic | L::RecursiveAlias(_) | L::Interface(..), S::Unknown) => true,
        (L::Other(kind), S::Never) => kind == "never",
        (
            L::Function {
                params: Some(params),
                returns,
                throws,
            },
            S::Function(sdk_params, sdk_returns, sdk_throws),
        ) => {
            params.len() == sdk_params.len()
                && params
                    .iter()
                    .zip(sdk_params)
                    .all(|(a, b)| same(a, b, linked))
                && same(returns, sdk_returns, linked)
                && same(throws, sdk_throws, linked)
        }
        (L::Future(of, throws), S::Future(sdk_of, sdk_throws)) => {
            same(of, sdk_of, linked) && same(throws, sdk_throws, linked)
        }
        (L::Literal(v), S::Literal(s)) => super::library::literal_spelling(v) == *s,
        (L::BigIntLiteral(v), S::Literal(s)) => format!("{v}n") == *s,
        (L::Class(id) | L::Enum(id) | L::EnumVariant(id, _), S::Named(name)) => linked
            .described(*id)
            .is_some_and(|def| def.qualified == *name),
        (L::Interface(id, args, _), S::Named(name)) if args.is_empty() => linked
            .described(*id)
            .is_some_and(|def| def.qualified == *name),
        (L::Generic(id, args) | L::Interface(id, args, _), S::Generic(name, sdk_args)) => {
            linked
                .described(*id)
                .is_some_and(|def| def.qualified == *name)
                && args.len() == sdk_args.len()
                && args.iter().zip(sdk_args).all(|(a, b)| same(a, b, linked))
        }
        (L::TypeParam(a), S::Param(b)) => a == b,
        // A function type inside another value: the library writes it
        // without its parts (a function value there can be released, not
        // called or passed back), so any function shape of the SDK's is it.
        (L::Function { params: None, .. }, S::Function(..)) => true,
        // A template describes a projection as `erased`, with no type
        // parameter: the instance the call derives describes the type.
        (L::Other(kind), S::Projection(..)) => kind == "erased",
        (L::Optional(a), S::Optional(b)) | (L::List(a), S::List(b)) => same(a, b, linked),
        (L::Map(k1, v1), S::Map(k2, v2)) => same(k1, k2, linked) && same(v1, v2, linked),
        (L::Tuple(a), S::Tuple(b)) | (L::Union(a), S::Union(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y, linked))
        }
        _ => false,
    }
}

/// The class and enum ids a library type mentions (not through class bodies).
pub(crate) fn mentions(ty: &DescribedTy, out: &mut Vec<u32>) {
    match ty {
        DescribedTy::Class(id) | DescribedTy::Enum(id) | DescribedTy::EnumVariant(id, _) => {
            out.push(*id);
        }
        DescribedTy::Generic(id, args) => {
            out.push(*id);
            for t in args {
                mentions(t, out);
            }
        }
        DescribedTy::Interface(id, args, assoc) => {
            out.push(*id);
            for t in args {
                mentions(t, out);
            }
            for (_, t) in assoc {
                mentions(t, out);
            }
        }
        DescribedTy::Optional(a) | DescribedTy::List(a) => mentions(a, out),
        DescribedTy::Map(k, v) => {
            mentions(k, out);
            mentions(v, out);
        }
        DescribedTy::Tuple(items) | DescribedTy::Union(items) => {
            for t in items {
                mentions(t, out);
            }
        }
        DescribedTy::Function {
            params,
            returns,
            throws,
        } => {
            for t in params.iter().flatten() {
                mentions(t, out);
            }
            mentions(returns, out);
            mentions(throws, out);
        }
        DescribedTy::Future(of, throws) => {
            mentions(of, out);
            mentions(throws, out);
        }
        DescribedTy::Alias { body, .. } => mentions(body, out),
        _ => {}
    }
}
