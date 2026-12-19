use std::{path::Path, sync::Arc};

use baml_db::ProjectDatabase;
use bex_engine::{BexCallArg, BexEngine, BexExternalValue, FunctionCallContextBuilder};
use bex_vm::debug::{BytecodeFormat, display_program};
use bex_vm_types::{Function, Object, Program};
pub use indexmap::IndexMap;
#[cfg(test)]
use insta::{assert_snapshot, with_settings};
use sys_native::SysOpsExt;

pub use crate::stdlib_prefix::{
    OptLevel, compile_multi_file, compile_source, compile_source_with_opt,
};

#[cfg(test)]
const SNAPSHOT_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/snapshots/engine");

#[cfg(test)]
macro_rules! engine_snapshot {
    ($name:expr, $output:expr) => {
        with_settings!({ snapshot_path => SNAPSHOT_PATH, omit_expression => true }, {
            assert_snapshot!($name, $output);
        });
    };
}

pub struct TestOutput {
    pub bytecode: String,
    pub result: Result<BexExternalValue, bex_engine::EngineError>,
}

pub fn display_user_functions(program: &Program) -> String {
    display_user_functions_with_options(program, false)
}

pub fn function_index(program: &Program, name: &str) -> Option<usize> {
    program
        .rendered_callables()
        .get(name)
        .map(|callable| callable.object.raw())
}

pub fn named_and_interface_body_functions(
    program: &Program,
) -> impl Iterator<Item = (String, usize)> + '_ {
    program
        .rendered_callables()
        .into_iter()
        .map(|(name, callable)| (name, callable.object.raw()))
        .chain(program.objects.iter().enumerate().filter_map(|(idx, obj)| {
            match obj {
                bex_vm_types::Object::Function(f) if f.is_interface_body() => Some((
                    program
                        .function_name(bex_vm_types::ObjectIndex::from_raw(idx))
                        .unwrap_or_else(|| {
                            unreachable!("every pooled function is placed by a package")
                        }),
                    idx,
                )),
                _ => None,
            }
        }))
}

pub fn display_user_functions_with_options(program: &Program, show_auto_derive: bool) -> String {
    let mut functions: Vec<(String, &Function)> = named_and_interface_body_functions(program)
        .filter_map(|(name, idx)| match program.objects.get(idx) {
            Some(Object::Function(f)) => {
                if !f.origin.is_user_callable() {
                    return None;
                }
                if !show_auto_derive && f.origin.is_auto_derived() {
                    return None;
                }
                let display_name = name
                    .strip_prefix("user.")
                    .unwrap_or(name.as_str())
                    .to_owned();
                Some((display_name, &**f))
            }
            _ => None,
        })
        .collect();
    functions.sort_by(|(a, _), (b, _)| a.cmp(b));
    display_program(&functions, BytecodeFormat::Textual)
}

pub fn bound_pool(program: &Program) -> bex_heap::BexHeap {
    let mut objects = program.objects.0.clone();
    bex_vm_types::types::box_compile_time_constants(&mut objects, &[]);
    let mut heap = bex_heap::BexHeap::build_unsealed_default(objects);
    heap.bind_type_heads();
    heap.assert_switch_tables_dispatch();
    heap
}

pub fn declared_type_tag(program: &Program, fq_name: &str) -> Option<baml_type::typetag::TypeTag> {
    program.packages.iter().find_map(|package| {
        [
            &package.classes,
            &package.enums,
            &package.interfaces,
            &package.type_aliases,
        ]
        .into_iter()
        .flatten()
        .find(|(path, _)| path.under(&package.name).render_dotted(false) == fq_name)
        .and_then(|(_, object)| program.objects[*object].declaration_tag())
    })
}

pub fn classes_named(program: &Program, name: &str) -> Vec<(String, baml_type::typetag::TypeTag)> {
    let path = bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new(name));
    program
        .packages
        .iter()
        .filter_map(|package| {
            let object = package.classes.get(&path)?;
            Some((
                path.under(&package.name).display_name().to_string(),
                program.objects[*object].declaration_tag()?,
            ))
        })
        .collect()
}

pub fn bound_function(heap: &bex_heap::BexHeap, idx: usize) -> Option<&Function> {
    let ptr = heap.compile_time_ptr(idx);
    match unsafe { ptr.get() } {
        Object::Function(f) => Some(&**f),
        _ => None,
    }
}

pub fn display_user_functions_bound(program: &Program) -> String {
    let heap = bound_pool(program);
    let mut functions: Vec<(String, &Function)> = named_and_interface_body_functions(program)
        .filter_map(|(name, idx)| {
            let f = bound_function(&heap, idx)?;
            if !f.origin.is_user_callable() {
                return None;
            }
            let display_name = name.strip_prefix("user.").unwrap_or(&name).to_owned();
            Some((display_name, f))
        })
        .collect();
    functions.sort_by(|(a, _), (b, _)| a.cmp(b));
    display_program(&functions, BytecodeFormat::Textual)
}

fn resolve_entry_name(program: &Program, entry: &str) -> String {
    let callables = program.rendered_callables();
    if callables.contains_key(entry) {
        return entry.to_owned();
    }
    let qualified = format!("user.{entry}");
    if callables.contains_key(qualified.as_str()) {
        return qualified;
    }
    panic!("function '{entry}' not found in program (tried '{entry}' and 'user.{entry}')")
}

fn resolve_args(
    program: &Program,
    entry: &str,
    args: IndexMap<&str, BexExternalValue>,
) -> Vec<BexCallArg> {
    let resolved_entry = resolve_entry_name(program, entry);
    let function_idx = program
        .rendered_callables()
        .get(resolved_entry.as_str())
        .map(|callable| callable.object.raw())
        .unwrap_or_else(|| panic!("function '{entry}' not found in program"));

    let function = match program.objects.get(function_idx) {
        Some(Object::Function(f)) => f,
        other => panic!(
            "expected Function object for '{entry}', got {:?}",
            other.map(std::mem::discriminant)
        ),
    };

    for provided in args.keys() {
        if !function.param_names.iter().any(|p| p == provided) {
            panic!("unexpected argument '{provided}' for function '{entry}'");
        }
    }

    let required_count = function
        .param_names
        .iter()
        .enumerate()
        .filter(|(idx, _)| {
            !function
                .param_has_default
                .get(*idx)
                .copied()
                .unwrap_or(false)
        })
        .count();

    if args.len() < required_count || args.len() > function.param_names.len() {
        panic!(
            "argument count mismatch for function '{entry}': expected between {} and {}, got {}",
            required_count,
            function.param_names.len(),
            args.len()
        );
    }

    function
        .param_names
        .iter()
        .enumerate()
        .map(|(idx, param_name)| {
            if let Some(value) = args.get(param_name.as_str()).cloned() {
                BexCallArg::Provided(Box::new(value))
            } else if function
                .param_has_default
                .get(idx)
                .copied()
                .unwrap_or(false)
            {
                BexCallArg::OmittedDefault
            } else {
                panic!("missing argument '{param_name}' for function '{entry}'")
            }
        })
        .collect()
}

pub async fn run_test(
    source: &str,
    entry: &str,
    args: IndexMap<&str, BexExternalValue>,
    opt: OptLevel,
) -> TestOutput {
    run_test_with_options(source, entry, args, opt, false).await
}

pub async fn run_test_with_options(
    source: &str,
    entry: &str,
    args: IndexMap<&str, BexExternalValue>,
    opt: OptLevel,
    show_auto_derive: bool,
) -> TestOutput {
    let program = compile_source_with_opt(source, opt);
    run_compiled(program, entry, args, show_auto_derive).await
}

pub async fn run_compiled(
    program: Program,
    entry: &str,
    args: IndexMap<&str, BexExternalValue>,
    show_auto_derive: bool,
) -> TestOutput {
    let bytecode = display_user_functions_with_options(&program, show_auto_derive);

    let resolved_entry = resolve_entry_name(&program, entry);

    let positional_args = resolve_args(&program, entry, args);

    let engine = BexEngine::new_with_runtime_compiler(
        program,
        Arc::new(sys_ops::SysOps::native()),
        Vec::new(),
        bex_project::runtime_compiler(),
    )
    .expect("Failed to create BexEngine");
    let engine = Arc::new(engine);

    let result = engine
        .call_function_bound_args(
            &resolved_entry,
            positional_args,
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    TestOutput { bytecode, result }
}

pub async fn try_call_by_name(
    program: Program,
    name: &str,
) -> Result<BexExternalValue, bex_engine::EngineError> {
    let engine = BexEngine::new_with_runtime_compiler(
        program,
        Arc::new(sys_ops::SysOps::native()),
        Vec::new(),
        bex_project::runtime_compiler(),
    )
    .expect("Failed to create BexEngine");
    let engine = Arc::new(engine);
    engine
        .call_function_bound_args(
            name,
            Vec::new(),
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
}

pub use baml_db::testing::TestDbExt;

pub fn db_with_root(root: &Path) -> ProjectDatabase {
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn newline_rules_preserve_runtime_values_after_formatting() {
        let source = concat!(
            include_str!("../baml_src/newline_parsing/newline_parsing.baml"),
            "\nfunction main() -> bool { verify(true) && verify(false) }\n",
        );
        let mut versions = vec![source.to_owned()];
        for line_width in [40, 100] {
            let options = baml_fmt::FormatOptions {
                line_width,
                ..Default::default()
            };
            let formatted = baml_fmt::format(source, &options).expect("format newline fixture");
            assert_eq!(baml_fmt::format(&formatted, &options).unwrap(), formatted);
            versions.push(formatted);
        }
        for source in versions {
            let output = run_test(&source, "main", IndexMap::new(), OptLevel::One).await;
            assert_eq!(output.result, Ok(BexExternalValue::Bool(true)), "{source}");
        }
    }

    #[tokio::test]
    async fn crlf_source_has_the_same_string_values_as_lf() {
        let lf = concat!(
            "function main() -> string {\n",
            "    let quoted = \"a\nb\";\n",
            "    let backtick = `\n",
            "        c\n",
            "        d\n",
            "        `;\n",
            "    let lone = \"lone\rcr\";\n",
            "    `${quoted}|${backtick}|\\r|${lone}`\n",
            "}\n",
        );
        let crlf = lf.replace('\n', "\r\n");
        let expected = Ok(BexExternalValue::String("a\nb|c\nd|\r|lone\ncr".into()));
        for source in [lf, crlf.as_str()] {
            let output = run_test(source, "main", IndexMap::new(), OptLevel::One).await;
            assert_eq!(output.result, expected, "{source:?}");
        }
    }

    #[tokio::test]
    async fn source_call_omitted_default_executes_in_callee_scope() {
        let output = run_test(
            r#"
            function add(base: int, amount: int = base + 2) -> int {
              base + amount
            }

            function main() -> int {
              add(5)
            }
            "#,
            "main",
            IndexMap::new(),
            OptLevel::One,
        )
        .await;

        assert_eq!(output.result, Ok(BexExternalValue::Int(12)));
        engine_snapshot!(
            "source_call_omitted_default_executes_in_callee_scope_bytecode",
            output.bytecode
        );
    }

    #[tokio::test]
    async fn host_call_omission_is_distinct_from_explicit_null() {
        let source = r#"
        function is_null(value: int? = 7) -> bool {
          value == null
        }
        "#;

        let program = compile_source_with_opt(source, OptLevel::One);
        let omitted = run_compiled(program.clone(), "is_null", IndexMap::new(), false).await;
        assert_eq!(omitted.result, Ok(BexExternalValue::Bool(false)));

        let mut args = IndexMap::new();
        args.insert("value", BexExternalValue::Null);
        let explicit_null = run_compiled(program, "is_null", args, false).await;
        assert_eq!(explicit_null.result, Ok(BexExternalValue::Bool(true)));
    }

    #[tokio::test]
    async fn bound_args_reject_argument_count_mismatch() {
        let program = compile_source_with_opt(
            "function main(x: int, y: int = 1) -> int { x + y }",
            OptLevel::One,
        );
        let engine = Arc::new(
            BexEngine::new(program, Arc::new(sys_ops::SysOps::native()), Vec::new())
                .expect("engine"),
        );

        let err = engine
            .call_function_bound_args(
                "main",
                vec![BexCallArg::Provided(Box::new(BexExternalValue::Int(1)))],
                FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
                true,
            )
            .await
            .expect_err("argument count mismatch should be rejected");

        assert!(
            matches!(&err, bex_engine::EngineError::TypeMismatch { message } if message.contains("expects 2 argument(s), got 1")),
            "{err}"
        );
    }

    #[tokio::test]
    async fn bound_args_reject_omitted_default_for_required_param() {
        let program = compile_source_with_opt("function main(x: int) -> int { x }", OptLevel::One);
        let engine = Arc::new(
            BexEngine::new(program, Arc::new(sys_ops::SysOps::native()), Vec::new())
                .expect("engine"),
        );

        let err = engine
            .call_function_bound_args(
                "main",
                vec![BexCallArg::OmittedDefault],
                FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
                true,
            )
            .await
            .expect_err("omitted required argument should be rejected");

        assert!(
            matches!(&err, bex_engine::EngineError::TypeMismatch { message } if message.contains("cannot be omitted")),
            "{err}"
        );
    }

    #[tokio::test]
    async fn narrowed_function_value_preserves_source_defaults() {
        let output = run_test(
            r#"
            function combine(x: int, a: int = 10, b: int = 100) -> int {
              x + a + b
            }

            function main() -> int {
              let f: (x: int, b?: int) -> int throws never = combine;
              f(1, b = 5)
            }
            "#,
            "main",
            IndexMap::new(),
            OptLevel::One,
        )
        .await;

        assert_eq!(output.result, Ok(BexExternalValue::Int(16)));
        engine_snapshot!(
            "narrowed_function_value_preserves_source_defaults_bytecode",
            output.bytecode
        );
    }
}
