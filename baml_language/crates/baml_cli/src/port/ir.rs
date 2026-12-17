//! Owned, structured subset after resolving Rust calls and desugared loops.
use crate::baml_codegen::Item;

#[derive(Clone, PartialEq)]
pub enum Type {
    Unit,
    Int,
    Byte,
    Bytes16,
    U8x16,
    Float,
    Bool,
    String,
    Char,
    IntVec,
    Chars,
    Bytes,
    ExitCode,
    Optional(Box<Type>),
    Named(String),
    Tuple(Vec<Type>),
    Array(Box<Type>),
    Function(Vec<Type>, Box<Type>),
    Map(Box<Type>, Box<Type>),
}

pub struct Program {
    pub adapters: Vec<Item>,
    pub declarations: std::collections::BTreeMap<String, Declaration>,
    pub functions: Vec<Function>,
    pub tests: Vec<Test>,
}

pub enum Declaration {
    Class(Vec<(String, Type)>),
    Union(Vec<String>),
}

pub struct Function {
    pub name: String,
    pub params: Vec<(String, Type)>,
    pub result: Type,
    pub body: Vec<Stmt>,
}

pub struct Test {
    pub name: String,
    pub body: Vec<Stmt>,
    pub should_panic: ShouldPanic,
}

pub enum ShouldPanic {
    No,
    Yes,
    /// The panic message must contain this text.
    Expected(String),
}

pub enum Stmt {
    Advance(String, Expr),
    Push(Expr, Expr),
    Eval(Expr),
    AssertEqual(Expr, Expr),
    AssertFalse(Expr),
    Let(String, Expr),
    Range(String, Expr, Expr),
    Repeat(String, Expr, Expr),
    Assign(Expr, Expr),
    Swap(String, String),
    If(Expr, Vec<Stmt>),
    IfLet(Pattern, Expr, Vec<Stmt>),
    WhileLet(Pattern, Expr, Vec<Stmt>),
    Destructure(Pattern, Expr),
    IfElse(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    Update(String, &'static str, Expr),
    Break,
    Continue,
    Block(Vec<Stmt>),
    For {
        index: Option<String>,
        item: String,
        items: Expr,
        body: Vec<Stmt>,
    },
    Return(Expr),
}

pub struct Expr {
    pub ty: Type,
    pub kind: Kind,
}

pub enum Pattern {
    Wildcard,
    Binding(String, Option<Box<Pattern>>),
    Literal(Expr),
    Type(Type),
    Class(String, Vec<(String, Pattern)>),
    Tuple(Vec<Pattern>),
    Slice(Vec<Pattern>, Option<Box<Pattern>>, Vec<Pattern>),
    Or(Vec<Pattern>),
}

pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: ArmBody,
}

pub enum ArmBody {
    Value(Expr),
    Statements(Vec<Stmt>),
}

pub enum Kind {
    BytePrefix(Box<Expr>, Box<Expr>, bool),
    ByteEnd(Box<Expr>, bool),
    Panic(String),
    /// A panic whose message is computed.
    PanicWith(Box<Expr>),
    TryOption(Box<Expr>),
    ByteSuffix(String),
    Get(Box<Expr>, Box<Expr>),
    Utf8Bytes(Box<Expr>),
    RangeIter(Box<Expr>, Box<Expr>, bool),
    Slice(Box<Expr>, Option<Box<Expr>>, Option<Box<Expr>>),
    BinarySearch(Box<Expr>, Box<Expr>, Box<Expr>),
    Lambda(Vec<String>, Vec<Stmt>),
    Invoke(Box<Expr>, Vec<Expr>),
    Match(Box<Expr>, Vec<MatchArm>),
    Tuple(Vec<Expr>),
    Null,
    EmptyMap,
    Construct(String, Vec<(String, Expr)>),
    Field(Box<Expr>, String),
    Method(Box<Expr>, &'static str, Vec<Expr>),
    Not(Box<Expr>),
    ParseU32(Box<Expr>),
    Array(Vec<Expr>),
    Load16(Box<Expr>),
    Block(Vec<Stmt>, Box<Expr>),
    Select(Box<Expr>, Box<Expr>, Box<Expr>),
    String(String),
    Call(String, Vec<Expr>),
    StaticCall(&'static str, &'static str, Vec<Expr>),
    Local(String),
    Integer(u128),
    Float(f64),
    Bool(bool),
    CharMax,
    Binary(&'static str, Box<Expr>, Box<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Chars(Box<Expr>),
    Length(Box<Expr>),
    IsEmpty(Box<Expr>),
    ToFloat(Box<Expr>),
    Abs(Box<Expr>),
    Min(Box<Expr>, Box<Expr>),
    Max(Box<Expr>, Box<Expr>),
    BoolToInt(Box<Expr>),
}
