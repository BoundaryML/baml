use baml_base::RustDirective;
use baml_bcu::mir::{MirFunctionKind, Terminator};
use baml_mir_linker::{LinkedMirProgram, PackageKind};

use crate::reach::{HookKind, ReachableSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadModel {
    /// One task at a time: no heap access needs synchronization. The
    /// executable tells the runtime so (`PACK_FLAG_SINGLE_THREADED`), and the
    /// runtime then never runs two BAML tasks at once, so the guarantee holds
    /// whatever a Rust function does. Tasks only switch at safepoints and
    /// suspension points, never inside an inline heap access.
    Single,
    /// Tasks may run in parallel: only objects escape analysis proves
    /// thread-local skip synchronization.
    Multi,
}

/// The thread model of the program `reach` describes.
///
/// Only an executable can be single-threaded: a library's host may call it
/// from any number of threads, and `executable` says the output is not one.
/// The runtime enforces [`ThreadModel::Single`], so the conditions below only
/// pick the programs whose BAML code has nothing to run in parallel (Rust
/// futures, such as network I/O, still do): those where no `spawn`,
/// no finalizer task running `drop` hooks, no user async Rust function
/// (which can start BAML calls of its own), and no `reflect.Package.compile`
/// (whose new code can do any of these) is reachable. A standard library
/// async function that starts BAML calls would have them serialized.
pub fn thread_model(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    executable: bool,
) -> ThreadModel {
    let spawns = || {
        reach.funcs.iter().any(|spec| {
            spec.mir_body(program)
                .blocks
                .iter()
                .any(|block| matches!(block.terminator, Some(Terminator::Spawn { .. })))
        })
    };
    let finalizes = || {
        reach
            .class_hooks
            .values()
            .any(|hooks| hooks[HookKind::Drop as usize].is_some())
    };
    let async_user_rust = || {
        reach.rust_fns().any(|spec| {
            let (pkg, func) = program.func(spec.fid);
            !matches!(program.package(*pkg).kind, PackageKind::Language(_))
                && matches!(
                    &func.body.kind,
                    MirFunctionKind::Builtin { rust: Some(meta), .. }
                        if meta.directives.has(RustDirective::Async)
                )
        })
    };
    if !executable || reach.has_runtime_compile() || spawns() || finalizes() || async_user_rust() {
        ThreadModel::Multi
    } else {
        ThreadModel::Single
    }
}

#[cfg(test)]
mod tests {
    use baml_base::{Name, RustDirectives};
    use baml_bcu::{
        FuncId, LocalFunc, LocalTypeDecl, LocalTypeDef,
        mir::{BlockId, BuiltinKind, RuntimeTy, RustFnMeta, Terminator},
    };
    use baml_mir_linker::testing::{
        block, body, bytecode, call, class_decl, copy, free, func, linked_program, local, ret, tmp,
        type_def,
    };

    use super::*;
    use crate::{CompileRoots, reach::analyze};

    fn model(
        first: Terminator,
        types: Vec<LocalTypeDef>,
        others: Vec<LocalFunc>,
        executable: bool,
    ) -> ThreadModel {
        let mut funcs = vec![func(
            free("main"),
            bytecode(
                0,
                body(
                    vec![tmp(RuntimeTy::Int), tmp(RuntimeTy::Int)],
                    vec![block(0, Vec::new(), first), ret(1)],
                ),
            ),
        )];
        funcs.extend(others);
        let program = linked_program("threads_test", types, Vec::new(), funcs);
        let reach = analyze(&program, &CompileRoots::root_package(&program));
        thread_model(&program, &reach, executable)
    }

    fn plain() -> Terminator {
        Terminator::Goto { target: BlockId(1) }
    }

    fn returns_at_once(name: &str, arity: usize) -> LocalFunc {
        func(
            free(name),
            bytecode(
                arity,
                body(vec![tmp(RuntimeTy::Int); arity + 1], vec![ret(0)]),
            ),
        )
    }

    fn rust_func(directives: RustDirectives) -> LocalFunc {
        let mut rust = returns_at_once("native", 0);
        rust.body.kind = MirFunctionKind::Builtin {
            kind: BuiltinKind::Vm,
            native_key__vm_only: None,
            rust: Some(RustFnMeta {
                crate_name: Some(Name::new("user_crate")),
                directives,
            }),
        };
        rust
    }

    #[test]
    fn an_executable_that_starts_no_task_is_single_threaded() {
        assert_eq!(
            model(plain(), Vec::new(), Vec::new(), true),
            ThreadModel::Single
        );
    }

    #[test]
    fn a_library_may_be_called_from_many_threads() {
        assert_eq!(
            model(plain(), Vec::new(), Vec::new(), false),
            ThreadModel::Multi
        );
    }

    #[test]
    fn a_spawn_runs_a_second_task() {
        let spawn = Terminator::Spawn {
            plan: copy(1),
            future: local(0),
            resume: BlockId(1),
            is_global: false,
        };
        assert_eq!(
            model(spawn, Vec::new(), Vec::new(), true),
            ThreadModel::Multi
        );
        let global_spawn = Terminator::Spawn {
            plan: copy(1),
            future: local(0),
            resume: BlockId(1),
            is_global: true,
        };
        assert_eq!(
            model(global_spawn, Vec::new(), Vec::new(), true),
            ThreadModel::Multi
        );
    }

    #[test]
    fn a_drop_hook_runs_on_the_finalizer_task() {
        let class = |drop_hook| {
            let mut decl = class_decl(Vec::new());
            decl.drop_hook = drop_hook;
            vec![type_def("Handle", LocalTypeDecl::Class(decl))]
        };
        let hook = || vec![returns_at_once("drop", 1)];
        assert_eq!(
            model(plain(), class(None), hook(), true),
            ThreadModel::Single
        );
        assert_eq!(
            model(plain(), class(Some(FuncId::new(1))), hook(), true),
            ThreadModel::Multi
        );
    }

    #[test]
    fn an_async_user_rust_function_may_start_calls() {
        let calls_rust = || call(FuncId::new(1), Vec::new(), 0, 1);
        assert_eq!(
            model(
                calls_rust(),
                Vec::new(),
                vec![rust_func(RustDirectives::NONE)],
                true
            ),
            ThreadModel::Single
        );
        assert_eq!(
            model(
                calls_rust(),
                Vec::new(),
                vec![rust_func(RustDirectives::NONE.with(RustDirective::Async))],
                true
            ),
            ThreadModel::Multi
        );
    }
}
