use baml_base::{Name, SourceFile, line_index::LineIndex};
use baml_compiler2_hir::{
    body::{FunctionBody, function_body},
    item_data::{
        MethodOwner, class_data, file_functions, function_data, function_llm_meta,
        function_source_map, impl_block_data, impl_enclosing_class, interface_data,
        llm_prompt_segments, method_owner,
    },
    loc::{DeclRef, FunctionLoc},
};
use num_bigint::BigUint;
use text_size::TextRange;

mod calls;
mod lines;
mod npath;
pub mod shadow;
mod structure;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMetrics {
    pub functions: Vec<FunctionMetrics>,
    pub files: Vec<FileMetrics>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionMetrics {
    pub name: Name,
    pub file: SourceFile,
    pub span: TextRange,
    pub lines: u32,
    pub params: u32,
    pub cyclomatic: u32,
    pub cognitive: u32,
    pub nesting: u32,
    pub npath: BigUint,
    pub exits: u32,
    pub fan_in: u32,
    pub fan_out: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMetrics {
    pub file: SourceFile,
    pub lines: u32,
    pub tests: u32,
    pub test_lines: u32,
}

pub fn project_metrics(db: &dyn baml_compiler2_hir::Db, files: &[SourceFile]) -> ProjectMetrics {
    measure(db, files).0
}

pub(crate) fn measure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    files: &[SourceFile],
) -> (ProjectMetrics, Vec<(FunctionLoc<'db>, calls::Callees<'db>)>) {
    let mut functions = Vec::new();
    let mut file_metrics = Vec::new();
    let mut all_callees = Vec::new();
    for &file in files {
        let tree = baml_parser::typed_tree(db, file);
        let lines = LineIndex::new(file.text(db));
        let (code, tests, test_lines) = lines::file_lines(&tree, &lines);
        file_metrics.push(FileMetrics {
            file,
            lines: code,
            tests,
            test_lines,
        });
        let file_fns = file_functions(db, file);
        for &function in file_fns {
            let data = function_data(db, function);
            if data.name.contains('@') || baml_compiler2_ast::is_init_test_function(&data.name) {
                continue;
            }
            let llm = function_llm_meta(db, function).is_some();
            let Some((structure, npath, callees)) = analyze(db, file_fns, function, &data.name)
            else {
                continue;
            };
            let span = function_source_map(db, function).span;
            let params = data
                .params
                .iter()
                .filter(|p| !llm || !baml_compiler2_ast::is_injected_llm_param(&p.name))
                .count();
            let fan_out = callees
                .iter()
                .filter(|&&callee| callee != DeclRef::Source(function))
                .count();
            functions.push(FunctionMetrics {
                name: qualified_name(db, function, &data.name),
                file,
                span,
                lines: count(lines::code_lines(&tree, &lines, span).len()),
                params: count(params),
                cyclomatic: 1 + structure.decisions,
                cognitive: structure.cognitive,
                nesting: structure.max_nesting,
                npath,
                exits: 1 + structure.explicit_exits,
                fan_in: 0,
                fan_out: count(fan_out),
            });
            all_callees.push((function, callees));
        }
    }

    let graph: Vec<_> = all_callees
        .iter()
        .map(|(loc, callees)| (*loc, callees))
        .collect();
    for (metrics, links) in functions.iter_mut().zip(calls::link(&graph)) {
        metrics.fan_in = links.fan_in;
        metrics.cognitive += u32::from(links.recursive);
    }

    (
        ProjectMetrics {
            functions,
            files: file_metrics,
        },
        all_callees,
    )
}

type Analysis<'db> = (structure::Structure, BigUint, calls::Callees<'db>);

fn analyze<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    file_fns: &[FunctionLoc<'db>],
    function: FunctionLoc<'db>,
    name: &Name,
) -> Option<Analysis<'db>> {
    if function_llm_meta(db, function).is_some() {
        let segments = llm_prompt_segments(db, function).as_ref()?;
        let spec = spec_companion(db, file_fns, function, name)?;
        let FunctionBody::Expr(body) = &*function_body(db, spec) else {
            return None;
        };
        return Some((
            structure::walk_template(body, segments),
            npath::npath_template(body, segments),
            calls::prompt_callees(db, spec, body, segments),
        ));
    }
    let FunctionBody::Expr(body) = &*function_body(db, function) else {
        return None;
    };
    let root = body.root_expr?;
    Some((
        structure::walk_expr(body, root),
        npath::npath_expr(body, root),
        calls::body_callees(db, function, body),
    ))
}

fn spec_companion<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    file_fns: &[FunctionLoc<'db>],
    function: FunctionLoc<'db>,
    name: &Name,
) -> Option<FunctionLoc<'db>> {
    let spec_name = format!("{name}@spec");
    let owner = method_owner(db, function);
    file_fns.iter().copied().find(|&candidate| {
        function_data(db, candidate).name == spec_name && method_owner(db, candidate) == owner
    })
}

fn qualified_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    name: &Name,
) -> Name {
    let owner = match method_owner(db, function) {
        None => return name.clone(),
        Some(MethodOwner::Class(class)) => class_data(db, class).name.to_string(),
        Some(MethodOwner::Interface(interface)) => interface_data(db, interface).name.to_string(),
        Some(MethodOwner::Impl(block)) => match impl_enclosing_class(db, block) {
            Some(class) => class_data(db, class).name.to_string(),
            None => {
                let data = impl_block_data(db, block);
                data.type_refs.display(data.for_target).to_string()
            }
        },
    };
    Name::new(format!("{owner}.{name}"))
}

pub(crate) fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests;
