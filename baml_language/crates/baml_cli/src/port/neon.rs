//! Scalar helpers for AArch64 NEON. Function parameters ensure each operand
//! is evaluated once, even when a lane is read more than once.
use crate::ir::{Expr, Function, Kind, Stmt, Type};

macro_rules! intrinsics {
    ($($op:ident => $export:ident),+ $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub enum Neon { $($op),+ }
        impl Neon {
            pub const ALL: &[Self] = &[$(Self::$op),+];
            pub fn name(self) -> &'static str {
                match self { $(Self::$op => stringify!($export)),+ }
            }
        }
    };
}

intrinsics! {
    Load => vld1q_u8, Lane => vgetq_lane_u8, Splat => vdupq_n_u8,
    Sum => vaddvq_u8, ReduceMax => vmaxvq_u8, ReduceMin => vminvq_u8,
    Add => vaddq_u8, Sub => vsubq_u8, Mul => vmulq_u8,
    And => vandq_u8, Or => vorrq_u8, Xor => veorq_u8,
    Eq => vceqq_u8, Gt => vcgtq_u8, Ge => vcgeq_u8,
    Lt => vcltq_u8, Le => vcleq_u8, Min => vminq_u8, Max => vmaxq_u8,
}

fn local(name: &str, ty: Type) -> Expr {
    Expr {
        ty,
        kind: Kind::Local(name.into()),
    }
}

fn int(n: u128) -> Expr {
    Expr {
        ty: Type::Int,
        kind: Kind::Integer(n),
    }
}

fn binary(ty: Type, op: &'static str, a: Expr, b: Expr) -> Expr {
    Expr {
        ty,
        kind: Kind::Binary(op, Box::new(a), Box::new(b)),
    }
}

fn lane_op(op: Neon, a: Expr, b: Expr) -> Option<Expr> {
    use Neon::*;
    let wrapping = |op, a, b| binary(Type::Byte, "&", binary(Type::Int, op, a, b), int(255));
    // NEON comparisons produce all bits set, not the integer 1.
    let mask = |op, a, b| {
        Kind::Select(
            Box::new(binary(Type::Bool, op, a, b)),
            Box::new(int(255)),
            Box::new(int(0)),
        )
    };
    let kind = match op {
        Min | ReduceMin => Kind::Min(Box::new(a), Box::new(b)),
        Max | ReduceMax => Kind::Max(Box::new(a), Box::new(b)),
        Add | Sum => return Some(wrapping("+", a, b)),
        Sub => return Some(wrapping("-", a, b)),
        Mul => return Some(wrapping("*", a, b)),
        And => return Some(binary(Type::Byte, "&", a, b)),
        Or => return Some(binary(Type::Byte, "|", a, b)),
        Xor => return Some(binary(Type::Byte, "^", a, b)),
        Eq => mask("==", a, b),
        Gt => mask(">", a, b),
        Ge => mask(">=", a, b),
        Lt => mask("<", a, b),
        Le => mask("<=", a, b),
        Load | Lane | Splat => return None,
    };
    Some(Expr {
        ty: Type::Byte,
        kind,
    })
}

pub fn helper(op: Neon) -> Option<Function> {
    use Neon::*;
    let mut f = Function {
        name: format!("__port_{}", op.name()),
        params: vec![("a".into(), Type::U8x16)],
        result: Type::U8x16,
        body: Vec::new(),
    };
    let array = |name| local(name, Type::U8x16);
    let byte = |name| local(name, Type::Byte);
    match op {
        Load | Lane => return None,
        Splat => {
            f.params[0].1 = Type::Byte;
            f.body
                .push(Stmt::Repeat("result".into(), byte("a"), int(16)));
        }
        ReduceMax | ReduceMin | Sum => {
            f.result = Type::Byte;
            let initial = if op == ReduceMin { 255 } else { 0 };
            f.body.push(Stmt::Let("result".into(), int(initial)));
            let value = lane_op(op, byte("result"), byte("x"))?;
            f.body.push(Stmt::For {
                index: None,
                item: "x".into(),
                items: array("a"),
                body: vec![Stmt::Assign(byte("result"), value)],
            });
        }
        Add | Sub | Mul | And | Or | Xor | Eq | Gt | Ge | Lt | Le | Max | Min => {
            f.params.push(("b".into(), Type::U8x16));
            let rhs = Expr {
                ty: Type::Byte,
                kind: Kind::Index(Box::new(array("b")), Box::new(local("i", Type::Int))),
            };
            let value = lane_op(op, byte("x"), rhs)?;
            f.body.push(Stmt::Let(
                "result".into(),
                Expr {
                    ty: Type::IntVec,
                    kind: Kind::Array(vec![]),
                },
            ));
            f.body.push(Stmt::For {
                index: Some("i".into()),
                item: "x".into(),
                items: array("a"),
                body: vec![Stmt::Push(local("result", Type::IntVec), value)],
            });
        }
    }
    f.body.push(Stmt::Return(local("result", f.result.clone())));
    Some(f)
}
