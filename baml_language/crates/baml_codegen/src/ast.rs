use std::fmt::{self, Display, Formatter};

type Fields<T> = Vec<(String, T)>;

#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Void,
    Int,
    Float,
    Bool,
    String,
    Uint8Array,
    Named(String),
    /// A type in a namespace, such as `baml.panics.UserPanic`.
    Qualified(Vec<String>),
    Tuple(Vec<Ty>),
    Array(Box<Ty>),
    Optional(Box<Ty>),
    Function(Vec<Ty>, Box<Ty>),
    Union(Vec<Ty>),
    Map(Box<Ty>, Box<Ty>),
    /// A generic type applied to arguments, such as `Some<int>`.
    Apply(String, Vec<Ty>),
    BigInt,
    Null,
    Never,
    Unknown,
    /// `T throws E`; only valid as a function's result.
    Throws(Box<Ty>, Box<Ty>),
    /// `Name = T`: an associated type constraint, only valid as an argument
    /// of an interface in a bound, as in `I extends Iterator<Item = int>`.
    Assoc(String, Box<Ty>),
}

impl Ty {
    /// Whether `pred` holds for this type or any type nested in it.
    pub fn any(&self, pred: &mut impl FnMut(&Ty) -> bool) -> bool {
        if pred(self) {
            return true;
        }
        match self {
            Ty::Tuple(ts) | Ty::Union(ts) | Ty::Apply(_, ts) => ts.iter().any(|t| t.any(pred)),
            Ty::Array(t) | Ty::Optional(t) | Ty::Assoc(_, t) => t.any(pred),
            Ty::Map(a, b) | Ty::Throws(a, b) => a.any(pred) || b.any(pred),
            Ty::Function(ps, r) => ps.iter().any(|t| t.any(pred)) || r.any(pred),
            Ty::Void
            | Ty::Int
            | Ty::Float
            | Ty::Bool
            | Ty::String
            | Ty::Uint8Array
            | Ty::Named(_)
            | Ty::Qualified(_)
            | Ty::BigInt
            | Ty::Null
            | Ty::Never
            | Ty::Unknown => false,
        }
    }
}

/// A type parameter and the interfaces it must implement.
#[derive(Clone)]
pub struct TypeParam {
    pub name: String,
    pub bounds: Vec<Ty>,
}

#[derive(Clone)]
pub enum Item {
    Comment(String),
    Alias(String, Ty),
    Class(String, Fields<Ty>),
    /// An opaque Rust type: from the named standard-library package, or with
    /// `None` from the package's own `baml_native` crates (BEP-092).
    RustClass {
        package: Option<String>,
        name: String,
    },
    Function(Function),
    Test(String, Vec<Stmt>),
    /// A top-level binding, set once at startup; code changes what it holds
    /// through its fields or elements.
    Const(String, Ty, Expr),
    Enum(String, Vec<String>),
    /// A class, function or alias with type parameters.
    Generic(Vec<String>, Box<Item>),
    /// A class, function or alias with bounded type parameters.
    Bounded(Vec<TypeParam>, Box<Item>),
    /// `interface Name<params> requires ... { type A; methods }`. A method
    /// with `Body::Declared` has no default.
    Interface {
        name: String,
        params: Vec<TypeParam>,
        requires: Vec<Ty>,
        /// Associated types, with the interfaces each must implement.
        types: Vec<TypeParam>,
        methods: Vec<Item>,
    },
    /// `implements<params> Interface for Target { type A = T; methods }`.
    Implements {
        params: Vec<TypeParam>,
        interface: Ty,
        target: Ty,
        types: Vec<(String, Ty)>,
        methods: Vec<Item>,
    },
}

pub fn render(items: impl IntoIterator<Item = Item>) -> Result<String, fmt::Error> {
    use std::fmt::Write;
    let mut out = String::new();
    for item in items {
        writeln!(out, "{item}")?;
    }
    Ok(out)
}

#[derive(Clone)]
pub struct Function {
    pub name: String,
    pub params: Fields<Ty>,
    pub result: Ty,
    pub body: Body,
}

#[derive(Clone)]
pub enum Body {
    /// No body: an interface method that implementors must define.
    Declared,
    /// Implemented in Rust: by the named standard-library package, or with
    /// `None` by the package's own `baml_native` crates (BEP-092).
    Rust(Option<String>),
    /// Implemented in Rust by the package's own crates, as an `async`
    /// function that may suspend the task (`//rust:async`).
    RustAsync,
    Block(Vec<Stmt>),
    /// Statements, then the function's value.
    Value(Vec<Stmt>, Expr),
}

#[derive(Clone)]
pub enum Pattern {
    Wildcard,
    Binding(String, Option<Box<Pattern>>),
    Literal(Expr),
    Type(Ty),
    Class(String, Fields<Pattern>),
    Tuple(Vec<Pattern>),
    Slice(Vec<Pattern>, Option<Box<Pattern>>, Vec<Pattern>),
    Or(Vec<Pattern>),
}

#[derive(Clone)]
pub struct Arm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Expr,
}

#[must_use]
#[derive(Clone)]
pub enum Expr {
    Var(String),
    String(String),
    Integer(u128),
    Float(f64),
    Bool(bool),
    Null,
    Array(Vec<Expr>),
    Map(Vec<(Expr, Expr)>),
    Tuple(Vec<Expr>),
    /// A class literal: the class, its type arguments where they are written,
    /// and its fields.
    Construct(String, Vec<Ty>, Fields<Expr>),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    /// Calls a function value. Unlike `Call`, a field callee is not a method.
    Invoke(Box<Expr>, Vec<Expr>),
    Lambda(Fields<Ty>, Ty, Vec<Stmt>),
    Not(Box<Expr>),
    Neg(Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    Match(Box<Expr>, Vec<Arm>),
    Block(Vec<Stmt>, Option<Box<Expr>>),
    /// `value catch (binding) { arms }`.
    Catch(Box<Expr>, Catch, String, Vec<Arm>),
    /// A non-negative `bigint` literal such as `18446744073709551615n`; wrap
    /// it in `Neg` for a negative one.
    BigInt(u128),
    /// A template string: `` `text ${expr} text` ``.
    Template(Vec<TemplatePart>),
    Throw(Box<Expr>),
    /// A generic function applied to type arguments: `decode<User>`.
    TypeArgs(Box<Expr>, Vec<Ty>),
}

#[derive(Clone)]
pub enum TemplatePart {
    Text(String),
    Expr(Expr),
}

#[derive(Clone)]
pub enum Catch {
    Errors,
    AllPanics,
}

#[derive(Clone)]
pub enum Stmt {
    Let(String, Option<Ty>, Expr),
    Destructure(Pattern, Expr),
    Eval(Expr),
    Assign(Expr, &'static str, Expr),
    If(Expr, Vec<Stmt>, Option<Vec<Stmt>>),
    While(Expr, Vec<Stmt>),
    IfLet(Pattern, Expr, Vec<Stmt>),
    WhileLet(Pattern, Expr, Vec<Stmt>),
    For(String, Expr, Vec<Stmt>),
    Return(Expr),
    /// `return;` from a function returning `void`.
    ReturnVoid,
    Break,
    Continue,
}

/// True for a BAML keyword, which the printer escapes when used as a name.
pub fn is_keyword(name: &str) -> bool {
    KEYWORDS.contains(&name)
}

/// `name` as the printer writes it: a keyword or a name BAML can't spell
/// becomes `__baml_` and its bytes in hex.
pub fn escape(name: &str) -> String {
    Name(name).to_string()
}

// Escape the prefix itself so an escaped keyword cannot alias a user name.
struct Name<'a>(&'a str);
impl Display for Name<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let s = self.0;
        if s.is_empty()
            || s.starts_with("__baml_")
            || KEYWORDS.contains(&s)
            || s.starts_with(|c: char| c.is_ascii_digit())
            || !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            f.write_str("__baml_")?;
            for byte in s.bytes() {
                write!(f, "{byte:02x}")?;
            }
            Ok(())
        } else {
            f.write_str(s)
        }
    }
}

/// A reference to an item, possibly through namespaces: `root.ns.Item`.
/// Each segment is escaped like a [`Name`].
struct PathName<'a>(&'a str);
impl Display for PathName<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for (i, seg) in self.0.split('.').enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            Name(seg).fmt(f)?;
        }
        Ok(())
    }
}

fn list<T: Display>(f: &mut Formatter<'_>, items: &[T], separator: &str) -> fmt::Result {
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            f.write_str(separator)?;
        }
        Display::fmt(item, f)?;
    }
    Ok(())
}

fn tuple<T: Display>(f: &mut Formatter<'_>, items: &[T]) -> fmt::Result {
    f.write_str("(")?;
    list(f, items, ", ")?;
    f.write_str(if items.len() == 1 { ",)" } else { ")" })
}

fn params(f: &mut Formatter<'_>, args: &[(String, Ty)], result: &Ty) -> fmt::Result {
    f.write_str("(")?;
    for (i, (name, ty)) in args.iter().enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        if name == "self" {
            f.write_str("self")?;
        } else {
            write!(f, "{}: {ty}", Name(name))?;
        }
    }
    write!(f, ") -> {result}")
}

impl Display for Ty {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Void => f.write_str("void"),
            Self::Int => f.write_str("int"),
            Self::Float => f.write_str("float"),
            Self::Bool => f.write_str("bool"),
            Self::String => f.write_str("string"),
            Self::Uint8Array => f.write_str("uint8array"),
            Self::Named(n) => PathName(n).fmt(f),
            Self::Assoc(n, t) => write!(f, "{} = {t}", Name(n)),
            Self::Qualified(path) => {
                for (i, n) in path.iter().enumerate() {
                    if i > 0 {
                        f.write_str(".")?;
                    }
                    Name(n).fmt(f)?;
                }
                Ok(())
            }
            Self::Tuple(items) => tuple(f, items),
            Self::Array(t) | Self::Optional(t) => {
                if matches!(**t, Self::Function(..) | Self::Union(_)) {
                    write!(f, "({t})")?;
                } else {
                    t.fmt(f)?;
                }
                f.write_str(if matches!(self, Self::Array(_)) {
                    "[]"
                } else {
                    "?"
                })
            }
            Self::Function(args, result) => {
                f.write_str("(")?;
                list(f, args, ", ")?;
                // Ported Rust never throws: a panic aborts instead.
                write!(f, ") -> {result} throws never")
            }
            Self::Union(items) => list(f, items, " | "),
            Self::Map(key, value) => write!(f, "map<{key}, {value}>"),
            Self::Apply(n, args) => {
                write!(f, "{}<", PathName(n))?;
                list(f, args, ", ")?;
                f.write_str(">")
            }
            Self::BigInt => f.write_str("bigint"),
            Self::Null => f.write_str("null"),
            Self::Never => f.write_str("never"),
            Self::Unknown => f.write_str("unknown"),
            Self::Throws(t, e) => write!(f, "{t} throws {e}"),
        }
    }
}

/// `<int, string>`.
fn type_args(f: &mut Formatter<'_>, tys: &[Ty]) -> fmt::Result {
    f.write_str("<")?;
    for (i, t) in tys.iter().enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        // A function type's `->` would end the argument list early.
        if matches!(t, Ty::Function(..)) {
            write!(f, "({t})")?;
        } else {
            write!(f, "{t}")?;
        }
    }
    f.write_str(">")
}

fn record<T: Display>(
    f: &mut Formatter<'_>,
    name: &str,
    tys: &[Ty],
    fields: &[(String, T)],
) -> fmt::Result {
    PathName(name).fmt(f)?;
    if !tys.is_empty() {
        type_args(f, tys)?;
    }
    f.write_str(" { ")?;
    for (key, value) in fields {
        write!(f, "{}: {value}, ", Name(key))?;
    }
    f.write_str("}")
}

impl Display for Pattern {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wildcard => f.write_str("_"),
            Self::Binding(n, pat) => {
                write!(f, "let {}", Name(n))?;
                match pat.as_deref() {
                    Some(p @ Self::Or(_)) => write!(f, ": ({p})"),
                    Some(p) => write!(f, ": {p}"),
                    None => Ok(()),
                }
            }
            Self::Literal(e) => e.fmt(f),
            Self::Type(t) => t.fmt(f),
            Self::Class(n, fields) => record(f, n, &[], fields),
            Self::Tuple(items) => tuple(f, items),
            Self::Slice(prefix, rest, suffix) => {
                f.write_str("[")?;
                for p in prefix {
                    write!(f, "{p}, ")?;
                }
                if let Some(p) = rest {
                    write!(f, "..{p}, ")?;
                }
                list(f, suffix, ", ")?;
                f.write_str("]")
            }
            Self::Or(items) => list(f, items, " | "),
        }
    }
}

impl Expr {
    pub fn var(n: impl Into<String>) -> Self {
        Self::Var(n.into())
    }
    pub fn binary(self, op: &'static str, rhs: Self) -> Self {
        Self::Binary(op, Box::new(self), Box::new(rhs))
    }
    pub fn call(self, args: Vec<Self>) -> Self {
        Self::Call(Box::new(self), args)
    }
    pub fn invoke(self, args: Vec<Self>) -> Self {
        Self::Invoke(Box::new(self), args)
    }
    pub fn field(self, n: impl Into<String>) -> Self {
        Self::Field(Box::new(self), n.into())
    }
    pub fn method(self, n: &str, args: Vec<Self>) -> Self {
        self.field(n).call(args)
    }
    pub fn index(self, i: Self) -> Self {
        Self::Index(Box::new(self), Box::new(i))
    }
    pub fn select(self, yes: Self, no: Self) -> Self {
        Self::If(Box::new(self), Box::new(yes), Box::new(no))
    }

    fn render(&self, f: &mut Formatter<'_>, min: u8) -> fmt::Result {
        let (left, right) = match self {
            Self::Binary(op, ..) => BINARY.iter().find(|(s, _)| s == op).ok_or(fmt::Error)?.1,
            Self::Lambda(..)
            | Self::Match(..)
            | Self::If(..)
            | Self::Catch(..)
            | Self::Throw(_)
            | Self::Block(..) => (0, 0),
            Self::Not(_) | Self::Neg(_) => (u8::MAX - 1, u8::MAX - 1),
            _ => (u8::MAX, u8::MAX),
        };
        if left < min {
            f.write_str("(")?;
        }
        match self {
            Self::Var(n) => PathName(n).fmt(f)?,
            Self::String(s) => write!(f, "{s:?}")?,
            Self::Integer(n) => n.fmt(f)?,
            Self::Float(n) => write!(f, "{n:?}")?,
            Self::Bool(b) => b.fmt(f)?,
            Self::Null => f.write_str("null")?,
            Self::Map(entries) => {
                f.write_str("{")?;
                for (i, (key, value)) in entries.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{key}: {value}")?;
                }
                f.write_str("}")?;
            }
            Self::Array(items) => {
                f.write_str("[")?;
                list(f, items, ", ")?;
                f.write_str("]")?;
            }
            Self::Tuple(items) => tuple(f, items)?,
            Self::Construct(n, tys, fields) => record(f, n, tys, fields)?,
            Self::Field(base, name) => {
                base.render(f, left)?;
                if name.parse::<usize>().is_ok() {
                    write!(f, ".{name}")?;
                } else {
                    write!(f, ".{}", Name(name))?;
                }
            }
            Self::Index(base, i) => {
                base.render(f, left)?;
                write!(f, "[{i}]")?;
            }
            Self::Invoke(fun, args) if !matches!(**fun, Self::Var(_)) => {
                f.write_str("(")?;
                fun.render(f, 0)?;
                f.write_str(")(")?;
                list(f, args, ", ")?;
                f.write_str(")")?;
            }
            Self::TypeArgs(fun, tys) => {
                fun.render(f, left)?;
                type_args(f, tys)?;
            }
            Self::Call(fun, args) | Self::Invoke(fun, args) => {
                fun.render(f, left)?;
                f.write_str("(")?;
                list(f, args, ", ")?;
                f.write_str(")")?;
            }
            Self::Not(e) => {
                f.write_str("!")?;
                e.render(f, right)?;
            }
            Self::Neg(e) => {
                f.write_str("-")?;
                e.render(f, right)?;
            }
            Self::Binary(op, a, b) => {
                a.render(f, left)?;
                write!(f, " {op} ")?;
                b.render(f, right)?;
            }
            Self::If(cond, yes, no) => write!(f, "if ({cond}) {{ {yes} }} else {{ {no} }}")?,
            Self::Match(input, arms) => {
                writeln!(f, "match ({input}) {{")?;
                for arm in arms {
                    arm.pattern.fmt(f)?;
                    if let Some(g) = &arm.guard {
                        write!(f, " if ({g})")?;
                    }
                    writeln!(f, " => {},", arm.body)?;
                }
                f.write_str("}")?;
            }
            Self::Lambda(args, result, body) => {
                params(f, args, result)?;
                block(f, body, None)?;
            }
            Self::Block(body, tail) => block(f, body, tail.as_deref())?,
            Self::Catch(value, kind, binding, arms) => {
                value.render(f, 1)?;
                let kw = match kind {
                    Catch::Errors => "catch",
                    Catch::AllPanics => "catch_all_panics",
                };
                write!(f, " {kw} ({}) {{ ", Name(binding))?;
                for arm in arms {
                    arm.pattern.fmt(f)?;
                    if let Some(g) = &arm.guard {
                        write!(f, " if ({g})")?;
                    }
                    write!(f, " => {}, ", arm.body)?;
                }
                f.write_str("}")?;
            }
            Self::BigInt(n) => write!(f, "{n}n")?,
            Self::Template(parts) => {
                f.write_str("`")?;
                for part in parts {
                    match part {
                        TemplatePart::Text(t) => {
                            for c in t.chars() {
                                match c {
                                    '`' | '\\' | '$' => write!(f, "\\{c}")?,
                                    '\n' => f.write_str("\\n")?,
                                    '\t' => f.write_str("\\t")?,
                                    '\r' => f.write_str("\\r")?,
                                    c => write!(f, "{c}")?,
                                }
                            }
                        }
                        TemplatePart::Expr(e) => write!(f, "${{{e}}}")?,
                    }
                }
                f.write_str("`")?;
            }
            Self::Throw(e) => write!(f, "throw {e}")?,
        }
        if left < min {
            f.write_str(")")?;
        }
        Ok(())
    }
}

impl Display for Expr {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.render(f, 0)
    }
}

fn block(f: &mut Formatter<'_>, body: &[Stmt], tail: Option<&Expr>) -> fmt::Result {
    writeln!(f, " {{")?;
    for s in body {
        writeln!(f, "{s}")?;
    }
    if let Some(e) = tail {
        writeln!(f, "{e}")?;
    }
    f.write_str("}")
}

impl Display for Stmt {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Let(n, ty, e) => {
                write!(f, "let {}", Name(n))?;
                if let Some(t) = ty {
                    write!(f, ": {t}")?;
                }
                write!(f, " = {e};")
            }
            Self::Destructure(p, e) => write!(f, "let {p} = {e};"),
            Self::Eval(e) => write!(f, "{e};"),
            Self::Assign(a, op, b) if ASSIGN.contains(op) => write!(f, "{a} {op} {b};"),
            Self::Assign(..) => Err(fmt::Error),
            Self::If(cond, yes, no) => {
                write!(f, "if ({cond})")?;
                block(f, yes, None)?;
                if let Some(no) = no {
                    f.write_str(" else")?;
                    block(f, no, None)?;
                }
                Ok(())
            }
            Self::While(cond, body) => {
                write!(f, "while ({cond})")?;
                block(f, body, None)
            }
            Self::WhileLet(p, e, body) | Self::IfLet(p, e, body) => {
                f.write_str(if matches!(self, Self::WhileLet(..)) {
                    "while "
                } else {
                    "if "
                })?;
                if !matches!(p, Pattern::Binding(..)) {
                    f.write_str("let ")?;
                }
                write!(f, "{p} = {e}")?;
                block(f, body, None)
            }
            Self::For(n, e, body) => {
                write!(f, "for (let {} in {e})", Name(n))?;
                block(f, body, None)
            }
            Self::Return(e) => write!(f, "return {e};"),
            Self::ReturnVoid => f.write_str("return;"),
            Self::Break => f.write_str("break;"),
            Self::Continue => f.write_str("continue;"),
        }
    }
}

struct Generics<'a>(&'a [TypeParam]);
impl Display for Generics<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return Ok(());
        }
        f.write_str("<")?;
        for (i, p) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            Name(&p.name).fmt(f)?;
            if !p.bounds.is_empty() {
                f.write_str(" extends ")?;
                list(f, &p.bounds, " & ")?;
            }
        }
        f.write_str(">")
    }
}

fn unbounded(names: &[String]) -> Vec<TypeParam> {
    names
        .iter()
        .map(|n| TypeParam {
            name: n.clone(),
            bounds: vec![],
        })
        .collect()
}

impl Display for Item {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.render(f, &[])
    }
}

impl Item {
    fn render(&self, f: &mut Formatter<'_>, generics: &[TypeParam]) -> fmt::Result {
        let g = Generics(generics);
        match self {
            Self::Comment(text) => {
                for line in text.lines() {
                    writeln!(f, "// {line}")?;
                }
            }
            Self::Alias(n, t) => writeln!(f, "type {}{g} = {t}", Name(n))?,
            Self::RustClass { package, name } => {
                f.write_str("rust ")?;
                if let Some(package) = package {
                    write!(f, "{package:?} ")?;
                }
                writeln!(f, "class {} {{}}", Name(name))?;
            }
            Self::Class(n, fields) => {
                writeln!(f, "class {}{g} {{", Name(n))?;
                for (key, ty) in fields {
                    writeln!(f, "{} {ty}", Name(key))?;
                }
                writeln!(f, "}}")?;
            }
            Self::Function(fun) => {
                match &fun.body {
                    Body::Rust(Some(package)) => write!(f, "rust {package:?} ")?,
                    Body::Rust(None) => f.write_str("rust ")?,
                    Body::RustAsync => f.write_str("//rust:async\nrust ")?,
                    Body::Declared | Body::Block(_) | Body::Value(..) => {}
                }
                write!(f, "function {}{g}", Name(&fun.name))?;
                params(f, &fun.params, &fun.result)?;
                match &fun.body {
                    Body::Rust(Some(_)) => f.write_str(" throws never")?,
                    Body::Rust(None) | Body::RustAsync => {}
                    Body::Declared => f.write_str(";")?,
                    Body::Block(body) => block(f, body, None)?,
                    Body::Value(body, value) => block(f, body, Some(value))?,
                }
                writeln!(f)?;
            }
            Self::Const(n, t, value) => writeln!(f, "const {}: {t} = {value};", Name(n))?,
            Self::Test(n, body) => {
                write!(f, "test {n:?}")?;
                block(f, body, None)?;
                writeln!(f)?;
            }
            Self::Enum(n, variants) => {
                writeln!(f, "enum {} {{", Name(n))?;
                for v in variants {
                    writeln!(f, "{}", Name(v))?;
                }
                writeln!(f, "}}")?;
            }
            Self::Generic(params, item) => item.render(f, &unbounded(params))?,
            Self::Bounded(params, item) => item.render(f, params)?,
            Self::Interface {
                name,
                params,
                requires,
                types,
                methods,
            } => {
                write!(f, "interface {}{}", Name(name), Generics(params))?;
                if !requires.is_empty() {
                    f.write_str(" requires ")?;
                    list(f, requires, ", ")?;
                }
                writeln!(f, " {{")?;
                for t in types {
                    write!(f, "type {}", Name(&t.name))?;
                    if !t.bounds.is_empty() {
                        f.write_str(" extends ")?;
                        list(f, &t.bounds, " & ")?;
                    }
                    writeln!(f)?;
                }
                for m in methods {
                    m.render(f, &[])?;
                }
                writeln!(f, "}}")?;
            }
            Self::Implements {
                params,
                interface,
                target,
                types,
                methods,
            } => {
                writeln!(f, "implements{} {interface} for {target} {{", Generics(params))?;
                for (n, t) in types {
                    writeln!(f, "type {} = {t}", Name(n))?;
                }
                for m in methods {
                    m.render(f, &[])?;
                }
                writeln!(f, "}}")?;
            }
        }
        Ok(())
    }
}

/// What a name visited by [`Item::visit_names`] refers to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameKind {
    /// A type, class or alias, including in patterns and constructors.
    Type,
    /// A variable, function or other value.
    Value,
}

impl Item {
    /// Calls `f` on every name the item refers to, so a generator can move
    /// items between namespaces after building them. Declared names and
    /// bindings are not visited.
    pub fn visit_names(&mut self, f: &mut dyn FnMut(NameKind, &mut String)) {
        match self {
            Self::Comment(_) | Self::RustClass { .. } | Self::Enum(..) => {}
            Self::Alias(_, t) => visit_ty(t, f),
            Self::Class(_, fields) => fields.iter_mut().for_each(|(_, t)| visit_ty(t, f)),
            Self::Function(fun) => {
                for (_, t) in &mut fun.params {
                    visit_ty(t, f);
                }
                visit_ty(&mut fun.result, f);
                match &mut fun.body {
                    Body::Rust(_) | Body::RustAsync | Body::Declared => {}
                    Body::Block(stmts) => visit_stmts(stmts, f),
                    Body::Value(stmts, value) => {
                        visit_stmts(stmts, f);
                        visit_expr(value, f);
                    }
                }
            }
            Self::Test(_, stmts) => visit_stmts(stmts, f),
            Self::Const(_, t, value) => {
                visit_ty(t, f);
                visit_expr(value, f);
            }
            Self::Generic(_, item) => item.visit_names(f),
            Self::Bounded(params, item) => {
                visit_params(params, f);
                item.visit_names(f);
            }
            Self::Interface {
                params,
                requires,
                types,
                methods,
                ..
            } => {
                visit_params(params, f);
                visit_params(types, f);
                for t in requires.iter_mut() {
                    visit_ty(t, f);
                }
                for m in methods.iter_mut() {
                    m.visit_names(f);
                }
            }
            Self::Implements {
                params,
                interface,
                target,
                types,
                methods,
            } => {
                visit_params(params, f);
                visit_ty(interface, f);
                visit_ty(target, f);
                for (_, t) in types.iter_mut() {
                    visit_ty(t, f);
                }
                for m in methods.iter_mut() {
                    m.visit_names(f);
                }
            }
        }
    }
}

fn visit_params(params: &mut [TypeParam], f: &mut dyn FnMut(NameKind, &mut String)) {
    for p in params {
        for t in &mut p.bounds {
            visit_ty(t, f);
        }
    }
}

fn visit_ty(t: &mut Ty, f: &mut dyn FnMut(NameKind, &mut String)) {
    match t {
        Ty::Named(n) => f(NameKind::Type, n),
        Ty::Apply(n, args) => {
            f(NameKind::Type, n);
            for t in args.iter_mut() {
                visit_ty(t, f);
            }
        }
        Ty::Tuple(ts) | Ty::Union(ts) => ts.iter_mut().for_each(|t| visit_ty(t, f)),
        Ty::Array(t) | Ty::Optional(t) => visit_ty(t, f),
        Ty::Function(ps, r) => {
            for t in ps.iter_mut() {
                visit_ty(t, f);
            }
            visit_ty(r, f);
        }
        Ty::Assoc(_, t) => visit_ty(t, f),
        Ty::Map(k, v) | Ty::Throws(k, v) => {
            visit_ty(k, f);
            visit_ty(v, f);
        }
        Ty::Void
        | Ty::Int
        | Ty::Float
        | Ty::Bool
        | Ty::String
        | Ty::Uint8Array
        | Ty::Qualified(_)
        | Ty::BigInt
        | Ty::Null
        | Ty::Never
        | Ty::Unknown => {}
    }
}

fn visit_stmts(stmts: &mut [Stmt], f: &mut dyn FnMut(NameKind, &mut String)) {
    for s in stmts {
        match s {
            Stmt::Let(_, t, e) => {
                if let Some(t) = t {
                    visit_ty(t, f);
                }
                visit_expr(e, f);
            }
            Stmt::Destructure(p, e) | Stmt::IfLet(p, e, _) | Stmt::WhileLet(p, e, _) => {
                visit_pattern(p, f);
                visit_expr(e, f);
                if let Stmt::IfLet(_, _, body) | Stmt::WhileLet(_, _, body) = s {
                    visit_stmts(body, f);
                }
            }
            Stmt::Eval(e) | Stmt::Return(e) => visit_expr(e, f),
            Stmt::Assign(p, _, e) => {
                visit_expr(p, f);
                visit_expr(e, f);
            }
            Stmt::If(c, then, els) => {
                visit_expr(c, f);
                visit_stmts(then, f);
                if let Some(els) = els {
                    visit_stmts(els, f);
                }
            }
            Stmt::While(c, body) | Stmt::For(_, c, body) => {
                visit_expr(c, f);
                visit_stmts(body, f);
            }
            Stmt::ReturnVoid | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn visit_pattern(p: &mut Pattern, f: &mut dyn FnMut(NameKind, &mut String)) {
    match p {
        Pattern::Wildcard => {}
        Pattern::Binding(_, sub) => {
            if let Some(sub) = sub {
                visit_pattern(sub, f);
            }
        }
        Pattern::Literal(e) => visit_expr(e, f),
        Pattern::Type(t) => visit_ty(t, f),
        Pattern::Class(n, fields) => {
            f(NameKind::Type, n);
            for (_, p) in fields.iter_mut() {
                visit_pattern(p, f);
            }
        }
        Pattern::Tuple(ps) | Pattern::Or(ps) => ps.iter_mut().for_each(|p| visit_pattern(p, f)),
        Pattern::Slice(before, rest, after) => {
            for p in before.iter_mut() {
                visit_pattern(p, f);
            }
            if let Some(rest) = rest {
                visit_pattern(rest, f);
            }
            for p in after.iter_mut() {
                visit_pattern(p, f);
            }
        }
    }
}

fn visit_arms(arms: &mut [Arm], f: &mut dyn FnMut(NameKind, &mut String)) {
    for a in arms {
        visit_pattern(&mut a.pattern, f);
        if let Some(g) = &mut a.guard {
            visit_expr(g, f);
        }
        visit_expr(&mut a.body, f);
    }
}

#[expect(
    clippy::many_single_char_names,
    reason = "IR walkers name nodes by the initial of their kind"
)]
fn visit_expr(e: &mut Expr, f: &mut dyn FnMut(NameKind, &mut String)) {
    match e {
        Expr::Var(n) => f(NameKind::Value, n),
        Expr::String(_)
        | Expr::Integer(_)
        | Expr::Float(_)
        | Expr::Bool(_)
        | Expr::Null
        | Expr::BigInt(_) => {}
        Expr::Array(xs) | Expr::Tuple(xs) => xs.iter_mut().for_each(|x| visit_expr(x, f)),
        Expr::Map(kvs) => kvs.iter_mut().for_each(|(k, v)| {
            visit_expr(k, f);
            visit_expr(v, f);
        }),
        Expr::Construct(n, tys, fields) => {
            f(NameKind::Type, n);
            for t in tys.iter_mut() {
                visit_ty(t, f);
            }
            for (_, v) in fields.iter_mut() {
                visit_expr(v, f);
            }
        }
        Expr::Field(x, _) | Expr::Not(x) | Expr::Neg(x) | Expr::Throw(x) => visit_expr(x, f),
        Expr::TypeArgs(x, tys) => {
            visit_expr(x, f);
            for t in tys.iter_mut() {
                visit_ty(t, f);
            }
        }
        Expr::Index(x, y) | Expr::Binary(_, x, y) => {
            visit_expr(x, f);
            visit_expr(y, f);
        }
        Expr::Call(callee, args) | Expr::Invoke(callee, args) => {
            visit_expr(callee, f);
            for x in args.iter_mut() {
                visit_expr(x, f);
            }
        }
        Expr::Lambda(ps, r, body) => {
            for (_, t) in ps.iter_mut() {
                visit_ty(t, f);
            }
            visit_ty(r, f);
            visit_stmts(body, f);
        }
        Expr::If(c, x, y) => {
            visit_expr(c, f);
            visit_expr(x, f);
            visit_expr(y, f);
        }
        Expr::Match(x, arms) => {
            visit_expr(x, f);
            visit_arms(arms, f);
        }
        Expr::Catch(x, _, _, arms) => {
            visit_expr(x, f);
            visit_arms(arms, f);
        }
        Expr::Block(stmts, value) => {
            visit_stmts(stmts, f);
            if let Some(v) = value {
                visit_expr(v, f);
            }
        }
        Expr::Template(parts) => {
            for p in parts {
                if let TemplatePart::Expr(x) = p {
                    visit_expr(x, f);
                }
            }
        }
    }
}
