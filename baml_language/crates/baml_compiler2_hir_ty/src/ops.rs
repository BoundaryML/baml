use baml_type::{
    DeclName, Name,
    interned::{InferInterface, InferTy, Ty},
};

use crate::impls::{resolve_impl, resolved_pin};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperatorDispatch {
    pub interface: &'static str,
    pub method: &'static str,
}

pub fn binary_operator(op: baml_compiler2_ast::BinaryOp) -> Option<OperatorDispatch> {
    use baml_compiler2_ast::BinaryOp;
    let dispatch = |interface, method| Some(OperatorDispatch { interface, method });
    match op {
        BinaryOp::Add => dispatch("Add", "add"),
        BinaryOp::Sub => dispatch("Subtract", "sub"),
        BinaryOp::Mul => dispatch("Multiply", "mul"),
        BinaryOp::Div => dispatch("Divide", "div"),
        BinaryOp::Mod => dispatch("Remainder", "rem"),
        BinaryOp::BitAnd => dispatch("BitAnd", "bit_and"),
        BinaryOp::BitOr => dispatch("BitOr", "bit_or"),
        BinaryOp::BitXor => dispatch("BitXor", "bit_xor"),
        BinaryOp::Shl => dispatch("ShiftLeft", "shl"),
        BinaryOp::Shr => dispatch("ShiftRight", "shr"),
        BinaryOp::Lt => dispatch("Compare", "lt"),
        BinaryOp::Le => dispatch("Compare", "le"),
        BinaryOp::Gt => dispatch("Compare", "gt"),
        BinaryOp::Ge => dispatch("Compare", "ge"),
        BinaryOp::Eq => dispatch("Equals", "eq"),
        BinaryOp::Ne => dispatch("Equals", "neq"),
        BinaryOp::And | BinaryOp::Or | BinaryOp::NullCoalesce => None,
    }
}

pub fn assign_operator(op: baml_compiler2_ast::AssignOp) -> OperatorDispatch {
    use baml_compiler2_ast::AssignOp;
    let dispatch = |interface, method| OperatorDispatch { interface, method };
    match op {
        AssignOp::Add => dispatch("Add", "add"),
        AssignOp::Sub => dispatch("Subtract", "sub"),
        AssignOp::Mul => dispatch("Multiply", "mul"),
        AssignOp::Div => dispatch("Divide", "div"),
        AssignOp::Mod => dispatch("Remainder", "rem"),
        AssignOp::BitAnd => dispatch("BitAnd", "bit_and"),
        AssignOp::BitOr => dispatch("BitOr", "bit_or"),
        AssignOp::BitXor => dispatch("BitXor", "bit_xor"),
        AssignOp::Shl => dispatch("ShiftLeft", "shl"),
        AssignOp::Shr => dispatch("ShiftRight", "shr"),
    }
}

pub fn unary_operator(op: baml_compiler2_ast::UnaryOp) -> Option<OperatorDispatch> {
    use baml_compiler2_ast::UnaryOp;
    match op {
        UnaryOp::Neg => Some(OperatorDispatch {
            interface: "Negate",
            method: "neg",
        }),
        UnaryOp::Not => None,
    }
}

pub const INDEX_DISPATCH: OperatorDispatch = OperatorDispatch {
    interface: "Index",
    method: "index",
};

pub fn operator_output(
    db: &dyn baml_compiler2_hir::Db,
    interface: &str,
    lhs: &Ty,
    rhs: Option<&Ty>,
) -> Option<Ty> {
    let resolved = resolve_impl(db, lhs, &operator_goal(db, interface, rhs)?)?;
    resolved_pin(db, &resolved, lhs, &Name::new("Output"))
}

fn operator_goal(
    db: &dyn baml_compiler2_hir::Db,
    interface: &str,
    rhs: Option<&Ty>,
) -> Option<InferInterface> {
    let baml = baml_compiler2_hir::package::lang_roots(db).get(baml_base::LangPackage::Baml)?;
    Some(InferInterface::new(
        DeclName::in_root(baml, vec![Name::new("ops")], Name::new(interface)),
        rhs.cloned()
            .into_iter()
            .collect::<Vec<_>>()
            .into_boxed_slice(),
        Box::new([]),
    ))
}

pub fn operator_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    dispatch: OperatorDispatch,
    lhs: &Ty,
    rhs: Option<&Ty>,
) -> Option<baml_compiler2_hir::loc::FunctionLoc<'db>> {
    let widen = |ty: &Ty| match ty.kind() {
        InferTy::Literal(literal, _) => Ty::intern(crate::infer::literal_base(literal)),
        _ => ty.clone(),
    };
    let lhs = widen(lhs);
    let rhs = rhs.map(widen);
    let method_name = Name::new(dispatch.method);

    if let Some(goal) = operator_goal(db, dispatch.interface, rhs.as_ref())
        && let Some(resolved) = resolve_impl(db, &lhs, &goal)
        && let Some(baml_compiler2_hir::loc::DeclRef::Source(func)) =
            resolved.provided_method(db, &method_name)
    {
        return Some(func);
    }

    let package = baml_compiler2_hir::package::lang_roots(db).get(baml_base::LangPackage::Baml)?;
    let Some(baml_compiler2_hir::contributions::Definition::Interface(iface)) =
        baml_compiler2_hir::package::package_items(db, package)
            .lookup_type(&[Name::new("ops")], &Name::new(dispatch.interface))
    else {
        return None;
    };
    baml_compiler2_hir::item_data::interface_data(db, iface)
        .methods
        .iter()
        .copied()
        .find(|&method| {
            baml_compiler2_hir::item_data::function_data(db, method).name == method_name
        })
}
