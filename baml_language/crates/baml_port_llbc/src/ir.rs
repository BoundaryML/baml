//! Structured IR between LLBC and BAML syntax.
//!
//! Locals are indices into a per-function table; names are chosen only when
//! the body is emitted. Everything else is a tree that mirrors BAML closely
//! enough that emission is a direct mapping.

use std::collections::BTreeMap;

use baml_codegen::Ty;

pub(crate) type LocalId = usize;
pub(crate) type Block = Vec<Stmt>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// Local 0: the function's result slot.
    Return,
    Param,
    /// A variable the Rust source names.
    User,
    /// A compiler temporary, or a local a std macro introduces.
    Temp,
    /// A match arm binder.
    Binder,
    /// Owned by a lambda merged into this table; outer passes leave it alone.
    Lambda,
}

#[derive(Clone, Debug)]
pub(crate) struct Local {
    pub name: Option<String>,
    pub ty: Ty,
    pub origin: Origin,
    /// The scrutinee of the match this binder shadows, whose name it takes.
    pub shadows: Option<LocalId>,
    /// A `&mut`, so the value of another place.
    pub lent: bool,
}

impl Local {
    pub(crate) fn new(name: Option<String>, ty: Ty, origin: Origin) -> Self {
        Local {
            name,
            ty,
            origin,
            shadows: None,
            lent: false,
        }
    }

    pub(crate) fn is_temp(&self) -> bool {
        self.origin == Origin::Temp
    }
}

/// A `bigint` literal: wide enough for both `i128::MIN` and `u128::MAX`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BigLit {
    pub(crate) negative: bool,
    pub(crate) magnitude: u128,
}

impl BigLit {
    pub(crate) fn to_i128(self) -> Option<i128> {
        if self.negative {
            0i128.checked_sub_unsigned(self.magnitude)
        } else {
            i128::try_from(self.magnitude).ok()
        }
    }
}

impl From<i128> for BigLit {
    fn from(v: i128) -> Self {
        Self {
            negative: v < 0,
            magnitude: v.unsigned_abs(),
        }
    }
}

impl From<u128> for BigLit {
    fn from(v: u128) -> Self {
        Self {
            negative: false,
            magnitude: v,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Lit {
    Int(i128),
    BigInt(BigLit),
    Float(String),
    Bool(bool),
    Str(String),
    Null,
}

/// Markers the lowering leaves for passes to resolve into BAML.
/// What an argument of a `fmt::Arguments` is formatted as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shown {
    /// Text, as it is.
    Text,
    Integer,
    /// A float; `single` when it is an `f32`, whose shortest digits are not
    /// those of the `f64` it is in BAML.
    Float {
        single: bool,
    },
    Hex {
        upper: bool,
    },
    /// As the value's own impl does.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    /// `IntoIterator::into_iter(x)` (args: what a `for` iterates, and `x` when
    /// that is something else).
    IntoIter,
    /// `Iterator::next(&mut it)` (args: `it`, the call outside a `for`).
    Next,
    /// `start..end` (args: start, end); `true` when the bounds are `bigint`.
    Range(bool),
    /// `xs.get(range)` (args: `xs`, the range) of a slice.
    Get,
    /// `s.get(range)` (args: `s`, the range) of a string.
    StrGet,
    /// `start..` (args: start).
    RangeFrom,
    /// `fmt::Arguments` from a template (args: template bytes, argument array).
    Format,
    /// An argument of a `fmt::Arguments` (args: the value, then the
    /// accessor that formats it when it is a handle).
    FmtArg(Shown),
    /// A failed `assert_eq!`/`assert_ne!`.
    AssertFailed,
    /// A closure's argument tuple; spread into the call.
    Untuple,
    /// `Index::index` (args: base, index): an element, or a slice for a range.
    IndexOf,
    /// `IndexMut::index_mut` by a range (args: the list, the range, and the
    /// hole it is unless a call takes it).
    SliceMut,
    /// An iterator adapter over a list, as a `baml.iter.Iterator` (args: the
    /// list, and how many of its last adapters take a closure).
    Pulled,
    /// `iter_mut` of a list of what BAML copies (args: the list).
    IterMut,
    /// A write to an item `iter_mut` gave (args: the local, the new value, and
    /// the hole it is outside a loop over the list).
    StoreItem,
    /// A closure std calls for its result alone, not the new values of its
    /// arguments (args: the closure, and the hole it is if it writes one).
    ResultOnly,
    /// `Index::index` of a string by a range of byte offsets (args: string, range).
    StrIndex,
    /// `v.drain(range)`, with the list and the range.
    Drain,
    /// Whether a `Cow` is `Owned`, which its BAML value doesn't say: the
    /// condition of an `if` whose branches have to do the same thing. Its
    /// operands are the `Cow`, and the hole it is when they don't.
    IsOwned,
    /// `Try::branch` on a `Result`: the scrutinee of a `?`.
    Try,
    /// `FromResidual::from_residual` on a `Result`: the error a `?` returns.
    FromResidual,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Expr {
    Local(LocalId),
    /// A top-level name such as a function, a constant or `Enum.Variant`.
    Path(Vec<String>),
    Lit(Lit),
    Not(Box<Expr>),
    Neg(Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    /// Calls a named function.
    Call(Vec<String>, Vec<Expr>),
    /// Calls a function value.
    Invoke(Box<Expr>, Vec<Expr>),
    Method(Box<Expr>, String, Vec<Expr>),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Construct(Ty, Vec<(String, Expr)>),
    Tuple(Vec<Expr>),
    Array(Vec<Expr>),
    Lambda(Vec<LocalId>, Ty, Block),
    If(Box<Expr>, Block, Block),
    Match(Box<Expr>, Vec<Arm>),
    Template(Vec<(String, Option<Expr>)>),
    Op(Op, Vec<Expr>),
    Throw(Box<Expr>),
    /// `value catch (e) { _ => handler }`.
    Catch(Box<Expr>, LocalId, Block),
    Block(Block),
    /// `Result::unwrap` (or `unwrap_err` when `err`) of a `Result<ok, error>`.
    Unwrap {
        value: Box<Expr>,
        ok: Ty,
        error: Ty,
        err: bool,
    },
    /// A construct the port does not handle yet, named so it is easy to find.
    /// When it has a type, the hole is a value of that type rather than `never`.
    Hole(String, Option<Ty>, Option<charon_lib::ast::SpanData>),
    /// A generic function with explicit type arguments, for a call whose
    /// type parameters BAML can't infer from the arguments.
    TypeArgs(Box<Expr>, Vec<Ty>),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Arm {
    pub pat: Pattern,
    pub guard: Option<Expr>,
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Pattern {
    Wild,
    /// `let x` or `let x: T`.
    Bind(LocalId, Option<Ty>),
    Lit(Lit),
    Path(Vec<String>),
    Type(Ty),
    Or(Vec<Pattern>),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Stmt {
    /// An assignment to a whole local; becomes a `let` at its first one.
    Set(LocalId, Expr),
    Let(LocalId, Option<Ty>, Expr),
    LetTuple(Vec<LocalId>, Expr),
    Assign(Expr, Expr),
    Expr(Expr),
    If(Expr, Block, Block),
    Match(Expr, Vec<Arm>),
    Loop(Block),
    While(Expr, Block),
    For(LocalId, Expr, Block),
    /// Exits the loop `n` levels out (0 is the innermost).
    Break(usize),
    Continue(usize),
    Return(Option<Expr>),
    /// The value of the enclosing block.
    Tail(Expr),
}

impl Expr {
    pub(crate) fn int(n: i128) -> Self {
        Self::Lit(Lit::Int(n))
    }
    pub(crate) fn null() -> Self {
        Self::Lit(Lit::Null)
    }
    pub(crate) fn str(s: impl Into<String>) -> Self {
        Self::Lit(Lit::Str(s.into()))
    }
    pub(crate) fn call(p: &str, args: Vec<Expr>) -> Self {
        Self::Call(p.split('.').map(str::to_string).collect(), args)
    }
    pub(crate) fn method(self, m: &str, args: Vec<Expr>) -> Self {
        Self::Method(Box::new(self), m.to_string(), args)
    }
    pub(crate) fn field(self, f: impl Into<String>) -> Self {
        Self::Field(Box::new(self), f.into())
    }
    pub(crate) fn bin(op: &'static str, a: Expr, b: Expr) -> Self {
        Self::Binary(op, Box::new(a), Box::new(b))
    }

    /// Calls `f` on each direct child expression, including those inside nested blocks.
    pub(crate) fn children_mut(&mut self, f: &mut dyn FnMut(&mut Expr)) {
        match self {
            Self::Local(_) | Self::Path(_) | Self::Lit(_) | Self::Hole(..) => {}
            Self::Not(a)
            | Self::Neg(a)
            | Self::Field(a, _)
            | Self::TypeArgs(a, _)
            | Self::Throw(a) => {
                f(a);
            }
            Self::Unwrap { value, .. } => f(value),
            Self::Block(b) => block_exprs_mut(b, f),
            Self::Catch(a, _, b) => {
                f(a);
                block_exprs_mut(b, f);
            }
            Self::Binary(_, a, b) | Self::Index(a, b) => {
                f(a);
                f(b);
            }
            Self::Call(_, xs) | Self::Tuple(xs) | Self::Array(xs) | Self::Op(_, xs) => {
                xs.iter_mut().for_each(f);
            }
            Self::Invoke(r, xs) | Self::Method(r, _, xs) => {
                f(r);
                xs.iter_mut().for_each(f);
            }
            Self::Construct(_, fs) => fs.iter_mut().for_each(|(_, e)| f(e)),
            Self::Lambda(_, _, b) => block_exprs_mut(b, f),
            Self::If(c, a, b) => {
                f(c);
                block_exprs_mut(a, f);
                block_exprs_mut(b, f);
            }
            Self::Match(c, arms) => {
                f(c);
                for arm in arms {
                    if let Some(g) = &mut arm.guard {
                        f(g);
                    }
                    block_exprs_mut(&mut arm.body, f);
                }
            }
            Self::Template(parts) => parts.iter_mut().filter_map(|(_, e)| e.as_mut()).for_each(f),
        }
    }

    /// Post-order rewrite of this expression and every expression under it.
    pub(crate) fn rewrite(&mut self, f: &mut dyn FnMut(&mut Expr)) {
        self.children_mut(&mut |c| c.rewrite(f));
        f(self);
    }

    /// Pre-order visit without mutation.
    pub(crate) fn visit(&self, f: &mut dyn FnMut(&Expr)) {
        f(self);
        match self {
            Self::Local(_) | Self::Path(_) | Self::Lit(_) | Self::Hole(..) => {}
            Self::Not(a)
            | Self::Neg(a)
            | Self::Field(a, _)
            | Self::TypeArgs(a, _)
            | Self::Throw(a) => {
                a.visit(f);
            }
            Self::Unwrap { value, .. } => value.visit(f),
            Self::Block(b) => block_visit(b, f),
            Self::Catch(a, _, b) => {
                a.visit(f);
                block_visit(b, f);
            }
            Self::Binary(_, a, b) | Self::Index(a, b) => {
                a.visit(f);
                b.visit(f);
            }
            Self::Call(_, xs) | Self::Tuple(xs) | Self::Array(xs) | Self::Op(_, xs) => {
                for x in xs {
                    x.visit(f);
                }
            }
            Self::Invoke(r, xs) | Self::Method(r, _, xs) => {
                r.visit(f);
                for x in xs {
                    x.visit(f);
                }
            }
            Self::Construct(_, fs) => fs.iter().for_each(|(_, e)| e.visit(f)),
            Self::Lambda(_, _, b) => block_visit(b, f),
            Self::If(c, a, b) => {
                c.visit(f);
                block_visit(a, f);
                block_visit(b, f);
            }
            Self::Match(c, arms) => {
                c.visit(f);
                for arm in arms {
                    if let Some(g) = &arm.guard {
                        g.visit(f);
                    }
                    block_visit(&arm.body, f);
                }
            }
            Self::Template(parts) => parts
                .iter()
                .filter_map(|(_, e)| e.as_ref())
                .for_each(|e| e.visit(f)),
        }
    }

    pub(crate) fn mentions(&self, l: LocalId) -> bool {
        let mut found = false;
        self.visit(&mut |e| found |= *e == Expr::Local(l));
        found
    }
}

impl Stmt {
    /// The statement's own expressions, not those of nested blocks.
    pub(crate) fn header_exprs_mut(&mut self, f: &mut dyn FnMut(&mut Expr)) {
        match self {
            Self::Set(_, e)
            | Self::Let(_, _, e)
            | Self::LetTuple(_, e)
            | Self::Expr(e)
            | Self::Tail(e)
            | Self::Return(Some(e))
            | Self::If(e, ..)
            | Self::Match(e, _)
            | Self::For(_, e, _) => f(e),
            Self::Assign(a, b) => {
                f(b);
                f(a);
            }
            Self::While(..)
            | Self::Loop(_)
            | Self::Break(_)
            | Self::Continue(_)
            | Self::Return(None) => {}
        }
    }

    pub(crate) fn header_exprs(&self, f: &mut dyn FnMut(&Expr)) {
        match self {
            Self::Set(_, e)
            | Self::Let(_, _, e)
            | Self::LetTuple(_, e)
            | Self::Expr(e)
            | Self::Tail(e)
            | Self::Return(Some(e))
            | Self::If(e, ..)
            | Self::Match(e, _)
            | Self::For(_, e, _) => f(e),
            Self::Assign(a, b) => {
                f(b);
                f(a);
            }
            Self::While(..)
            | Self::Loop(_)
            | Self::Break(_)
            | Self::Continue(_)
            | Self::Return(None) => {}
        }
    }

    /// Nested blocks, in evaluation order.
    pub(crate) fn blocks_mut(&mut self) -> Vec<&mut Block> {
        match self {
            Self::If(_, a, b) => vec![a, b],
            Self::Loop(b) | Self::While(_, b) | Self::For(_, _, b) => vec![b],
            Self::Match(_, arms) => arms.iter_mut().map(|a| &mut a.body).collect(),
            _ => vec![],
        }
    }

    pub(crate) fn blocks(&self) -> Vec<&Block> {
        match self {
            Self::If(_, a, b) => vec![a, b],
            Self::Loop(b) | Self::While(_, b) | Self::For(_, _, b) => vec![b],
            Self::Match(_, arms) => arms.iter().map(|a| &a.body).collect(),
            _ => vec![],
        }
    }

    /// Expressions evaluated by this statement outside its header: loop
    /// conditions and match guards.
    fn inner_exprs_mut(&mut self, f: &mut dyn FnMut(&mut Expr)) {
        match self {
            Self::While(c, _) => f(c),
            Self::Match(_, arms) => arms.iter_mut().filter_map(|a| a.guard.as_mut()).for_each(f),
            _ => {}
        }
    }

    fn inner_exprs(&self, f: &mut dyn FnMut(&Expr)) {
        match self {
            Self::While(c, _) => f(c),
            Self::Match(_, arms) => arms.iter().filter_map(|a| a.guard.as_ref()).for_each(f),
            _ => {}
        }
    }

    pub(crate) fn has_blocks(&self) -> bool {
        matches!(
            self,
            Self::If(..) | Self::Loop(_) | Self::While(..) | Self::For(..) | Self::Match(..)
        )
    }

    /// Every expression in the statement, nested blocks included.
    pub(crate) fn exprs_mut(&mut self, f: &mut dyn FnMut(&mut Expr)) {
        self.header_exprs_mut(f);
        self.inner_exprs_mut(f);
        for b in self.blocks_mut() {
            block_exprs_mut(b, f);
        }
    }

    pub(crate) fn visit_exprs(&self, f: &mut dyn FnMut(&Expr)) {
        self.header_exprs(f);
        self.inner_exprs(f);
        for b in self.blocks() {
            for s in b {
                s.visit_exprs(f);
            }
        }
    }

    /// Locals this statement (with nested blocks) assigns as a whole.
    pub(crate) fn visit_defs(&self, f: &mut dyn FnMut(LocalId)) {
        match self {
            Self::Set(l, _) | Self::Let(l, _, _) | Self::For(l, ..) => f(*l),
            Self::LetTuple(ls, _) => ls.iter().for_each(|l| f(*l)),
            Self::Match(_, arms) => {
                for arm in arms {
                    arm.pat.visit_binds(f);
                }
            }
            _ => {}
        }
        for b in self.blocks() {
            for s in b {
                s.visit_defs(f);
            }
        }
    }
}

impl Pattern {
    pub(crate) fn visit_binds(&self, f: &mut dyn FnMut(LocalId)) {
        match self {
            Self::Bind(l, _) => f(*l),
            Self::Or(ps) => ps.iter().for_each(|p| p.visit_binds(f)),
            _ => {}
        }
    }
}

pub(crate) fn block_exprs_mut(b: &mut [Stmt], f: &mut dyn FnMut(&mut Expr)) {
    for s in b {
        s.exprs_mut(f);
    }
}

pub(crate) fn block_visit(b: &Block, f: &mut dyn FnMut(&Expr)) {
    for s in b {
        s.visit_exprs(&mut |e| e.visit(f));
    }
}

/// Post-order rewrite of every expression in a block.
pub(crate) fn rewrite_block(b: &mut [Stmt], f: &mut dyn FnMut(&mut Expr)) {
    block_exprs_mut(b, &mut |e| e.rewrite(f));
}

/// Applies `f` to `b` and every block nested in it, innermost first; blocks
/// inside expressions (lambdas, `if` and `match` values) included.
pub(crate) fn for_each_block(b: &mut Block, f: &mut dyn FnMut(&mut Block)) {
    for s in b.iter_mut() {
        s.header_exprs_mut(&mut |e| expr_blocks(e, f));
        if let Stmt::While(c, _) = s {
            expr_blocks(c, f);
        }
        for inner in s.blocks_mut() {
            for_each_block(inner, f);
        }
    }
    f(b);
}

fn expr_blocks(e: &mut Expr, f: &mut dyn FnMut(&mut Block)) {
    match e {
        Expr::Lambda(_, _, b) | Expr::Block(b) => for_each_block(b, f),
        Expr::Catch(x, _, b) => {
            expr_blocks(x, f);
            for_each_block(b, f);
        }
        Expr::If(cond, then, els) => {
            expr_blocks(cond, f);
            for_each_block(then, f);
            for_each_block(els, f);
        }
        Expr::Match(scrutinee, arms) => {
            expr_blocks(scrutinee, f);
            for arm in arms {
                if let Some(g) = &mut arm.guard {
                    expr_blocks(g, f);
                }
                for_each_block(&mut arm.body, f);
            }
        }
        e => e.children_mut(&mut |c| expr_blocks(c, f)),
    }
}

/// Reads of each local in `b` (pattern binders count as one read, so their arm keeps them).
pub(crate) fn use_counts(b: &Block) -> BTreeMap<LocalId, usize> {
    fn go(b: &Block, out: &mut BTreeMap<LocalId, usize>) {
        for s in b {
            s.header_exprs(&mut |e| count(e, out));
            s.inner_exprs(&mut |e| count(e, out));
            if let Stmt::Match(_, arms) = s {
                for arm in arms {
                    arm.pat
                        .visit_binds(&mut |l| *out.entry(l).or_default() += 1);
                }
            }
            for inner in s.blocks() {
                go(inner, out);
            }
        }
    }
    fn count(e: &Expr, out: &mut BTreeMap<LocalId, usize>) {
        e.visit(&mut |x| match x {
            Expr::Local(l) => *out.entry(*l).or_default() += 1,
            Expr::Lambda(ps, _, _) => ps.iter().for_each(|p| *out.entry(*p).or_default() += 1),
            _ => {}
        });
    }
    let mut out = BTreeMap::new();
    go(b, &mut out);
    out
}

/// Whole-local assignments of each local in `b`, blocks inside expressions
/// included.
pub(crate) fn def_counts(b: &Block) -> BTreeMap<LocalId, usize> {
    let mut out = BTreeMap::new();
    let mut count = |b: &Block| {
        for s in b {
            s.visit_defs(&mut |l| *out.entry(l).or_default() += 1);
        }
    };
    count(b);
    block_visit(b, &mut |x| match x {
        Expr::Lambda(_, _, b) | Expr::Block(b) | Expr::Catch(_, _, b) => count(b),
        Expr::If(_, then, els) => {
            count(then);
            count(els);
        }
        Expr::Match(_, arms) => arms.iter().for_each(|a| count(&a.body)),
        _ => {}
    });
    out
}

/// Calls `f` with each outermost block in `e` that runs as part of it, so no
/// lambda's, and `leaf` with each other expression that holds no block.
pub(crate) fn own_blocks(e: &mut Expr, leaf: &mut dyn FnMut(&Expr), f: &mut dyn FnMut(&mut Block)) {
    match e {
        Expr::Block(b) => f(b),
        Expr::Catch(tried, _, b) => {
            own_blocks(tried, leaf, f);
            f(b);
        }
        Expr::If(cond, then, els) => {
            own_blocks(cond, leaf, f);
            f(then);
            f(els);
        }
        Expr::Match(scrutinee, arms) => {
            own_blocks(scrutinee, leaf, f);
            for arm in arms {
                if let Some(guard) = &mut arm.guard {
                    own_blocks(guard, leaf, f);
                }
                f(&mut arm.body);
            }
        }
        Expr::Lambda(..) => leaf(e),
        e => {
            leaf(e);
            e.children_mut(&mut |c| own_blocks(c, leaf, f));
        }
    }
}

/// True when control never reaches the end of `b`.
pub(crate) fn diverges(b: &[Stmt]) -> bool {
    match b.last() {
        Some(Stmt::Return(_) | Stmt::Break(_) | Stmt::Continue(_)) => true,
        Some(Stmt::Expr(Expr::Throw(_))) => true,
        Some(Stmt::Expr(Expr::Call(p, _))) => p.join(".") == "baml.sys.panic",
        Some(Stmt::If(_, a, b)) => diverges(a) && diverges(b),
        Some(Stmt::Match(_, arms)) => !arms.is_empty() && arms.iter().all(|a| diverges(&a.body)),
        Some(Stmt::Loop(body)) => !breaks_out(body, 0),
        _ => false,
    }
}

/// True when `b` contains a `break` that leaves the loop `depth` levels out of it.
fn breaks_out(b: &[Stmt], depth: usize) -> bool {
    b.iter().any(|s| match s {
        Stmt::Break(n) => *n == depth,
        Stmt::Loop(x) | Stmt::While(_, x) | Stmt::For(_, _, x) => breaks_out(x, depth + 1),
        s => s.blocks().iter().any(|x| breaks_out(x, depth)),
    })
}
