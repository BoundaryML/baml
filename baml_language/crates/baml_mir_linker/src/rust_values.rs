//! Rust functions as function values.
//!
//! A direct call of a `rust function` is compiled into its caller, so nothing
//! compiled exists that a value such as `paths.map(baml.fs.exists)` could point
//! to. The linker therefore gives each one a child that only calls it, in
//! [`MirFunction::lambdas`]. Native backends compile the child of a function
//! that is used as a value.

use baml_bcu::{
    FuncId,
    mir::{
        BasicBlock, BlockId, Constant, Local, LocalDecl, MirFunction, MirFunctionBody,
        MirFunctionKind, Operand, Place, RuntimeTy, Rvalue, Statement, StatementKind, Terminator,
        TyTemplate,
    },
};

use crate::LinkedMirProgram;

pub(crate) fn add_rust_values(program: &mut LinkedMirProgram) {
    for (index, (_, function)) in program.funcs.iter_mut().enumerate() {
        let body = &mut function.body;
        if matches!(body.kind, MirFunctionKind::Builtin { rust: Some(_), .. }) {
            let id = FuncId::new(u32::try_from(index).expect("a function id fits"));
            body.lambdas = vec![caller_of(id, body)];
        }
    }
}

/// `(a, b) -> { function<T>(a, b) }`. A Rust function has no default arguments,
/// so every argument is there.
fn caller_of(id: FuncId, function: &MirFunction) -> MirFunction {
    let type_arity = function
        .signature
        .as_ref()
        .map_or(0, |signature| signature.type_param_names.len());
    let result = Local(0);
    let first_type = 1 + function.arity;
    let copy = |index| Operand::Copy(Place::local(Local(index)));

    let load_types = (0..type_arity).map(|slot| Statement {
        kind: StatementKind::Assign {
            destination: Place::local(Local(first_type + slot)),
            value: Rvalue::LoadType {
                template: TyTemplate::TypeArgRef(u32::try_from(slot).expect("a slot fits")),
                scoped_ty: None,
            },
        },
        span: None,
    });
    let call = Terminator::Call {
        has_trace: false,
        callee: Operand::Constant(Constant::Function(id)),
        args: (first_type..first_type + type_arity)
            .chain(1..first_type)
            .map(copy)
            .collect(),
        ntypeargs: type_arity,
        destination: Place::local(result),
        target: BlockId(1),
        unwind: None,
    };
    let block = |id, statements, terminator| BasicBlock {
        id: BlockId(id),
        statements,
        terminator: Some(terminator),
        span: None,
        terminator_span: None,
        unwind: None,
        handling: None,
        inline: None,
        landing: None,
        shielded: false,
    };
    let local = LocalDecl {
        name: None,
        ty: RuntimeTy::Unknown,
        span: None,
        scope_span: None,
        is_captured: false,
        maybe_omitted: false,
        checked_unknown: false,
    };
    let body = MirFunctionBody {
        blocks: vec![
            block(0, load_types.collect(), call),
            block(1, Vec::new(), Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![local; first_type + type_arity],
        captures: Vec::new(),
    };
    MirFunction {
        kind: MirFunctionKind::Bytecode(body),
        ..function.clone()
    }
}
