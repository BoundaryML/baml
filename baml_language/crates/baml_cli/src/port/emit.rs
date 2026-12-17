//! Lower Rust operations to BAML syntax. Only the code generator prints syntax.
use crate::baml_codegen::{self as b, Body, Catch, Expr as E, Item, Pattern as P, Stmt as S, Ty};
use crate::ir::*;
use std::fmt;

pub fn entrypoint(helper: &str) -> Item {
    Item::Function(b::Function {
        name: "main".into(),
        params: vec![],
        result: Ty::Void,
        body: Body::Block(vec![S::Eval(
            E::var("baml")
                .field("sys")
                .method("exit", vec![E::var(helper).call(vec![])]),
        )]),
    })
}

impl Type {
    pub(crate) fn baml(&self) -> Ty {
        match self {
            Self::Unit => Ty::Void,
            Self::Int | Self::Byte | Self::ExitCode => Ty::Int,
            Self::Float => Ty::Float,
            Self::Bool => Ty::Bool,
            Self::String | Self::Char => Ty::String,
            Self::IntVec | Self::Bytes | Self::Bytes16 | Self::U8x16 => {
                Ty::Array(Box::new(Ty::Int))
            }
            Self::Chars => Ty::Array(Box::new(Ty::String)),
            Self::Optional(t) => Ty::Optional(Box::new(t.baml())),
            Self::Named(n) if n.contains('.') => Ty::Qualified(n.split('.').map(String::from).collect()),
            Self::Named(n) => Ty::Named(n.clone()),
            Self::Tuple(items) => Ty::Tuple(items.iter().map(Type::baml).collect()),
            Self::Array(t) => Ty::Array(Box::new(t.baml())),
            Self::Map(k, v) => Ty::Map(Box::new(k.baml()), Box::new(v.baml())),
            Self::Function(args, result) => Ty::Function(
                args.iter().map(Type::baml).collect(),
                Box::new(result.baml()),
            ),
        }
    }
}

impl Pattern {
    fn baml(self) -> P {
        let pats = |ps: Vec<Pattern>| ps.into_iter().map(Self::baml).collect();
        let sub = |p: Option<Box<Pattern>>| p.map(|p| Box::new(p.baml()));
        match self {
            Self::Wildcard => P::Wildcard,
            Self::Binding(n, p) => P::Binding(n, sub(p)),
            Self::Literal(e) => P::Literal(e.baml()),
            Self::Type(t) => P::Type(t.baml()),
            Self::Class(n, fields) => {
                P::Class(n, fields.into_iter().map(|(n, p)| (n, p.baml())).collect())
            }
            Self::Tuple(items) => P::Tuple(pats(items)),
            Self::Slice(a, r, b) => P::Slice(pats(a), sub(r), pats(b)),
            Self::Or(items) => P::Or(pats(items)),
        }
    }
}

/// A name, or a dotted path into a namespace such as `baml.time.Duration`.
fn path(n: &str) -> E {
    let mut parts = n.split('.');
    let head = E::var(parts.next().unwrap_or_default());
    parts.fold(head, |e, part| e.field(part))
}

fn bind(n: &str, e: E) -> S {
    S::Let(n.into(), None, e)
}
fn length(n: &str) -> E {
    E::var(n).method("length", vec![])
}
fn assert_equal(a: E, b: E) -> S {
    S::Eval(E::var("assert").method("equal", vec![a, b]))
}

fn slice(data: E, start: Option<E>, end: Option<E>) -> E {
    // BAML clamps invalid bounds; Rust panics.
    let data_name = "__port_data";
    let lo = || E::var("__port_start");
    let hi = || E::var("__port_end");
    let invalid = lo()
        .binary("<", E::Integer(0))
        .binary("||", hi().binary("<", lo()))
        .binary("||", hi().binary(">", length(data_name)));
    let panic = E::var("baml")
        .field("sys")
        .method("panic", vec![E::String("invalid Rust slice range".into())]);
    E::Block(
        vec![
            bind(data_name, data),
            bind("__port_start", start.unwrap_or(E::Integer(0))),
            bind("__port_end", end.unwrap_or_else(|| length(data_name))),
            S::If(invalid, vec![S::Eval(panic)], None),
        ],
        Some(Box::new(
            E::var(data_name).method("slice", vec![lo(), hi()]),
        )),
    )
}

// Match the rightmost duplicate selected by the pinned slice::binary_search_by_key.
fn binary_search(items: E, key: E, project: E) -> E {
    let size = || E::var("__port_size");
    let base = || E::var("__port_base");
    let half = || E::var("__port_half");
    let mid = || E::var("__port_mid");
    let compare = |i, op| {
        E::var("__port_project")
            .call(vec![E::var("__port_items").index(i)])
            .binary(op, E::var("__port_key"))
    };
    let found = size()
        .binary(">", E::Integer(0))
        .binary("&&", compare(base(), "=="));
    E::Block(
        vec![
            bind("__port_items", items),
            bind("__port_key", key),
            bind("__port_project", project),
            bind("__port_size", length("__port_items")),
            bind("__port_base", E::Integer(0)),
            S::While(
                size().binary(">", E::Integer(1)),
                vec![
                    bind("__port_half", size().binary("/", E::Integer(2))),
                    bind("__port_mid", base().binary("+", half())),
                    S::If(
                        compare(mid(), "<="),
                        vec![S::Assign(base(), "=", mid())],
                        None,
                    ),
                    S::Assign(size(), "-=", half()),
                ],
            ),
        ],
        Some(Box::new(found.select(base(), E::Null))),
    )
}

fn indexed(base: Expr, index: Expr) -> (E, E) {
    if let Kind::ByteSuffix(n) = base.kind {
        let offset = E::var(format!("__port_offset_{n}"));
        (E::var(n), offset.binary("+", index.baml()))
    } else {
        (base.baml(), index.baml())
    }
}

impl Expr {
    fn baml(self) -> E {
        let args = |xs: Vec<Expr>| xs.into_iter().map(Self::baml).collect();
        match self.kind {
            Kind::ByteEnd(data, last) => {
                let index = if last {
                    length("__port_bytes").binary("-", E::Integer(1))
                } else {
                    E::Integer(0)
                };
                let value = length("__port_bytes")
                    .binary(">", E::Integer(0))
                    .select(E::var("__port_bytes").index(index), E::Null);
                E::Block(
                    vec![bind("__port_bytes", data.baml())],
                    Some(Box::new(value)),
                )
            }
            Kind::BytePrefix(data, prefix, strip) => {
                let matches = E::var("__port_bytes")
                    .method("slice", vec![E::Integer(0), length("__port_prefix")])
                    .binary("==", E::var("__port_prefix"));
                let value = if strip {
                    matches.select(
                        E::var("__port_bytes").method(
                            "slice",
                            vec![length("__port_prefix"), length("__port_bytes")],
                        ),
                        E::Null,
                    )
                } else {
                    matches
                };
                E::Block(
                    vec![
                        bind("__port_bytes", data.baml()),
                        bind("__port_prefix", prefix.baml()),
                    ],
                    Some(Box::new(value)),
                )
            }
            Kind::Panic(message) => E::var("baml")
                .field("sys")
                .method("panic", vec![E::String(message)]),
            Kind::PanicWith(message) => E::var("baml")
                .field("sys")
                .method("panic", vec![message.baml()]),
            Kind::TryOption(value) => {
                let n = "__port_try";
                let binding = S::Let(n.into(), Some(value.ty.baml()), value.baml());
                let check = S::If(
                    E::var(n).binary("==", E::Null),
                    vec![S::Return(E::Null)],
                    None,
                );
                E::Block(vec![binding, check], Some(Box::new(E::var(n))))
            }
            Kind::ByteSuffix(n) => {
                slice(E::var(&n), Some(E::var(format!("__port_offset_{n}"))), None)
            }
            Kind::RangeIter(a, b, inclusive) => {
                let end = b.baml();
                let end = if inclusive {
                    end.binary("+", E::Integer(1))
                } else {
                    end
                };
                E::var("baml")
                    .field("iter")
                    .field("Range")
                    .method("new", vec![a.baml(), end])
            }
            Kind::Slice(data, a, b) => slice(data.baml(), a.map(|e| e.baml()), b.map(|e| e.baml())),
            Kind::BinarySearch(items, key, project) => {
                binary_search(items.baml(), key.baml(), project.baml())
            }
            Kind::Lambda(names, body) => {
                let Type::Function(types, result) = self.ty else {
                    unreachable!("typed lambda")
                };
                E::Lambda(
                    names
                        .into_iter()
                        .zip(types.iter().map(Type::baml))
                        .collect(),
                    result.baml(),
                    block(body),
                )
            }
            Kind::Invoke(fun, xs) => fun.baml().invoke(args(xs)),
            Kind::Tuple(items) => E::Tuple(args(items)),
            Kind::Match(input, arms) => {
                let arms = arms
                    .into_iter()
                    .map(|arm| b::Arm {
                        pattern: arm.pattern.baml(),
                        guard: arm.guard.map(Self::baml),
                        body: match arm.body {
                            ArmBody::Value(e) => e.baml(),
                            ArmBody::Statements(body) => E::Block(block(body), None),
                        },
                    })
                    .collect();
                // Erasing Some/None loses the optional type on constructors,
                // and a constructed variant would narrow the subject to itself.
                if matches!(input.ty, Type::Optional(_))
                    || matches!(input.kind, Kind::Construct(..))
                {
                    let name = "__port_subject";
                    let binding = S::Let(name.into(), Some(input.ty.baml()), input.baml());
                    let value = E::Match(Box::new(E::var(name)), arms);
                    E::Block(vec![binding], Some(Box::new(value)))
                } else {
                    E::Match(Box::new(input.baml()), arms)
                }
            }
            Kind::Null => E::Null,
            // An empty literal takes its key and value types from context.
            Kind::EmptyMap => {
                let name = "__port_map";
                let binding = S::Let(name.into(), Some(self.ty.baml()), E::Map(vec![]));
                E::Block(vec![binding], Some(Box::new(E::var(name))))
            }
            Kind::Construct(n, fields) => {
                E::Construct(n, fields.into_iter().map(|(k, v)| (k, v.baml())).collect())
            }
            Kind::Field(base, n) => base.baml().field(n),
            Kind::Get(base, index) => {
                let (base, index) = indexed(*base, *index);
                base.method("at", vec![index])
            }
            Kind::Utf8Bytes(text) => text
                .baml()
                .method("to_utf8", vec![])
                .method("to_array", vec![]),
            Kind::Method(base, n, xs) => base.baml().method(n, args(xs)),
            Kind::Not(e) => E::Not(Box::new(e.baml())),
            Kind::ParseU32(text) => {
                let n = || E::var("__port_n");
                let parsed = E::var("int").method("parse", vec![text.baml()]);
                let valid = n()
                    .binary("!=", E::Null)
                    .binary("&&", n().binary(">=", E::Integer(0)))
                    .binary("&&", n().binary("<=", E::Integer(u32::MAX.into())));
                E::Block(
                    vec![bind(
                        "__port_n",
                        E::Catch(
                            Box::new(parsed),
                            Catch::Errors,
                            "_".into(),
                            vec![wildcard_arm(E::Null)],
                        ),
                    )],
                    Some(Box::new(valid.select(n(), E::Null))),
                )
            }
            Kind::Load16(a) => a
                .baml()
                .method("slice", vec![E::Integer(0), E::Integer(16)]),
            Kind::Array(items) => E::Array(args(items)),
            Kind::Block(stmts, e) => E::Block(block(stmts), Some(Box::new(e.baml()))),
            Kind::Select(c, a, b) => c.baml().select(a.baml(), b.baml()),
            Kind::String(s) => E::String(s),
            // Dotted names are qualified BAML builtins such as `baml.io.print`.
            Kind::Call(n, xs) => {
                let mut parts = n.split('.');
                let head = E::var(parts.next().unwrap_or_default());
                parts.fold(head, E::field).call(args(xs))
            }
            Kind::StaticCall(owner, method, xs) => path(owner).method(method, args(xs)),
            Kind::Local(n) => E::var(n),
            Kind::Integer(n) => E::Integer(n),
            Kind::Float(n) => E::Float(n),
            Kind::Bool(v) => E::Bool(v),
            Kind::CharMax => E::String(char::MAX.to_string()),
            Kind::Binary(op, a, b) => a.baml().binary(op, b.baml()),
            Kind::Index(a, i) => {
                let (base, index) = indexed(*a, *i);
                base.index(index)
            }
            Kind::Chars(e) => e.baml().method("chars", vec![]),
            Kind::Length(e) => e.baml().method("length", vec![]),
            Kind::IsEmpty(e) => e.baml().binary("==", E::String(String::new())),
            Kind::ToFloat(e) => e.baml().binary("*", E::Float(1.0)),
            Kind::Abs(e) => e.baml().method("abs", vec![]),
            Kind::Min(a, b) => a.baml().method("min", vec![b.baml()]),
            Kind::Max(a, b) => a.baml().method("max", vec![b.baml()]),
            Kind::BoolToInt(e) => e.baml().select(E::Integer(1), E::Integer(0)),
        }
    }
}

fn block(body: Vec<Stmt>) -> Vec<S> {
    let mut out = Vec::new();
    let push = |n: &str, v| S::Eval(E::var(n).method("push", vec![v]));
    let empty = |n: &str| S::Let(n.into(), Some(Type::IntVec.baml()), E::Array(vec![]));
    for (i, stmt) in body.into_iter().enumerate() {
        let s = match stmt {
            Stmt::Advance(n, step) => {
                let offset = || E::var(format!("__port_offset_{n}"));
                let next = format!("__port_next_{i}");
                out.push(bind(&next, offset().binary("+", step.baml())));
                let invalid = E::var(&next)
                    .binary("<", offset())
                    .binary("||", E::var(&next).binary(">", length(&n)));
                let panic = E::var("baml")
                    .field("sys")
                    .method("panic", vec![E::String("invalid Rust slice range".into())]);
                out.push(S::If(invalid, vec![S::Eval(panic)], None));
                S::Assign(offset(), "=", E::var(next))
            }
            Stmt::Push(place, v) => S::Eval(place.baml().method("push", vec![v.baml()])),
            Stmt::Eval(v) => S::Eval(v.baml()),
            Stmt::AssertEqual(a, b) => assert_equal(a.baml(), b.baml()),
            Stmt::AssertFalse(e) => assert_equal(e.baml(), E::Bool(false)),
            Stmt::Range(n, a, b) => {
                let cursor = format!("__port_cursor_{i}");
                let end = format!("__port_end_{i}");
                out.push(bind(&cursor, a.baml()));
                out.push(bind(&end, b.baml()));
                out.push(empty(&n));
                S::While(
                    E::var(&cursor).binary("<", E::var(end)),
                    vec![
                        push(&n, E::var(&cursor)),
                        S::Assign(E::var(cursor), "+=", E::Integer(1)),
                    ],
                )
            }
            Stmt::Repeat(n, v, len) => {
                let value = format!("__port_repeat_{i}");
                let count = format!("__port_len_{i}");
                out.push(bind(&value, v.baml()));
                out.push(bind(&count, len.baml()));
                out.push(empty(&n));
                S::While(
                    length(&n).binary("<", E::var(count)),
                    vec![push(&n, E::var(value))],
                )
            }
            Stmt::Let(n, v) => S::Let(n, Some(v.ty.baml()), v.baml()),
            Stmt::Assign(a, b) => S::Assign(a.baml(), "=", b.baml()),
            Stmt::Update(n, op, v) => S::Assign(E::var(n), op, v.baml()),
            Stmt::Break => S::Break,
            Stmt::Continue => S::Continue,
            Stmt::Block(body) => S::Eval(E::Block(block(body), None)),
            Stmt::While(c, body) => S::While(c.baml(), block(body)),
            Stmt::IfElse(c, y, n) => S::If(c.baml(), block(y), Some(block(n))),
            Stmt::Swap(a, b) => {
                let tmp = format!("__port_swap_{i}");
                out.push(bind(&tmp, E::var(&a)));
                out.push(S::Assign(E::var(a), "=", E::var(&b)));
                S::Assign(E::var(b), "=", E::var(tmp))
            }
            Stmt::Destructure(p, e) => S::Destructure(p.baml(), e.baml()),
            Stmt::IfLet(p, e, body) => S::IfLet(p.baml(), e.baml(), block(body)),
            Stmt::WhileLet(p, e, body) => S::WhileLet(p.baml(), e.baml(), block(body)),
            Stmt::If(c, body) => S::If(c.baml(), block(body), None),
            Stmt::For {
                index,
                item,
                items,
                body,
            } => {
                let mut body = block(body);
                if let Some(n) = index {
                    out.push(bind(&n, E::Integer(0)));
                    body.push(S::Assign(E::var(n), "+=", E::Integer(1)));
                }
                // Preserve the common tuple type when some literal elements
                // contain nulls. Otherwise the inferred union is refutable.
                let iter = if matches!(items.kind, Kind::Array(_)) {
                    let name = format!("__port_items_{i}");
                    out.push(S::Let(name.clone(), Some(items.ty.baml()), items.baml()));
                    E::var(name)
                } else {
                    items.baml()
                };
                S::For(item, iter, body)
            }
            Stmt::Return(v) => S::Return(v.baml()),
        };
        out.push(s);
    }
    out
}

fn fields(items: Vec<(String, Type)>) -> Vec<(String, Ty)> {
    items.into_iter().map(|(n, t)| (n, t.baml())).collect()
}

impl Function {
    pub fn baml(self) -> Item {
        Item::Function(b::Function {
            name: self.name,
            params: fields(self.params),
            result: self.result.baml(),
            body: Body::Block(block(self.body)),
        })
    }
}

impl Declaration {
    pub fn baml(self, name: String) -> Item {
        match self {
            Self::Class(fs) => Item::Class(name, fields(fs)),
            Self::Union(names) => {
                Item::Alias(name, Ty::Union(names.into_iter().map(Ty::Named).collect()))
            }
        }
    }
}

fn wildcard_arm(body: E) -> b::Arm {
    b::Arm {
        pattern: P::Wildcard,
        guard: None,
        body,
    }
}

impl Program {
    pub fn emit(self) -> Result<String, fmt::Error> {
        let mut items = self.adapters;
        items.extend(self.declarations.into_iter().map(|(n, d)| d.baml(n)));
        items.extend(self.functions.into_iter().map(Function::baml));
        for test in self.tests {
            let mut body = block(test.body);
            match test.should_panic {
                ShouldPanic::No => {}
                ShouldPanic::Yes => {
                    let run = E::Block(body, Some(Box::new(E::Bool(false))));
                    let caught = E::Catch(
                        Box::new(run),
                        Catch::AllPanics,
                        "_".into(),
                        vec![wildcard_arm(E::Bool(true))],
                    );
                    body = vec![
                        bind("__port_panicked", caught),
                        assert_equal(E::var("__port_panicked"), E::Bool(true)),
                    ];
                }
                ShouldPanic::Expected(expected) => {
                    // Only `panic!` messages are known; other panics never
                    // contain the expected text.
                    let run = E::Block(body, Some(Box::new(E::Bool(false))));
                    let panic = "__port_panic";
                    let user = b::Arm {
                        pattern: P::Type(Ty::Qualified(
                            ["baml", "panics", "UserPanic"].map(String::from).to_vec(),
                        )),
                        guard: None,
                        body: E::var(panic)
                            .field("message")
                            .method("includes", vec![E::String(expected)]),
                    };
                    let caught = E::Catch(
                        Box::new(run),
                        Catch::AllPanics,
                        panic.into(),
                        vec![user, wildcard_arm(E::Bool(false))],
                    );
                    body = vec![
                        bind("__port_panicked", caught),
                        assert_equal(E::var("__port_panicked"), E::Bool(true)),
                    ];
                }
            }
            items.push(Item::Test(test.name.replace("::", "."), body));
        }
        b::render(items)
    }
}
