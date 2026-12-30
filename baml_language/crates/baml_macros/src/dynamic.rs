//! Macros in code that a running program compiles (`reflect.Package.compile`).
//!
//! The compiler cannot call the program that asks it, and keeps nothing between two
//! requests. So the program runs the macros, and asks again with what they returned
//! ([`MacroRuns`]): the macros are expanded from the start with the answers there
//! are, up to the first run that has none. That run is the response.

use std::path::Path;

use baml_db::{
    CheckedWorld, OptLevel, ProjectDatabase, SourceRoot,
    dynamic::{CompiledDynamicPackage, DynamicMounts, DynamicPackage, link_dynamic_package},
    unit::UnitDiagnostic,
};
use baml_type::dynamic_compile::{
    CompilerRequest, CompilerResponse, DynamicCompileRequest, MacroRuns, MacroStep,
};

use crate::{
    Host,
    run::{Answers, Entry, read_answers},
    tree,
};

/// Answers `request`. `emit` makes a package for the running program of a linked one.
pub fn respond<S>(
    request: &CompilerRequest,
    opt: OptLevel,
    emit: impl Fn(CompiledDynamicPackage) -> Result<S, Vec<UnitDiagnostic>>,
) -> CompilerResponse<S> {
    match request {
        CompilerRequest::Tree(question) => CompilerResponse::Tree(tree::answer(question)),
        CompilerRequest::Compile(request) => {
            compile(request, opt, &emit).unwrap_or_else(CompilerResponse::Err)
        }
    }
}

fn compile<S>(
    request: &DynamicCompileRequest,
    opt: OptLevel,
    emit: &dyn Fn(CompiledDynamicPackage) -> Result<S, Vec<UnitDiagnostic>>,
) -> Result<CompilerResponse<S>, Vec<UnitDiagnostic>> {
    let mut package = DynamicPackage::load(request)?;
    let (db, mounts) = package.parts();
    let mut replay = Replay {
        mounts,
        emit,
        runs: &request.macros,
        step: None,
    };
    crate::expand(db, &mut replay);
    if let Some(step) = replay.step {
        return Ok(CompilerResponse::Macros(step));
    }
    let compiled = emit(package.compile(opt)?)?;
    Ok(CompilerResponse::Ok(compiled))
}

/// Runs macros by looking up what they returned.
struct Replay<'a, S> {
    mounts: DynamicMounts<'a>,
    emit: &'a dyn Fn(CompiledDynamicPackage) -> Result<S, Vec<UnitDiagnostic>>,
    runs: &'a MacroRuns,
    /// The first run without an answer.
    step: Option<MacroStep<S>>,
}

/// A program by its key. It is not emitted before it has to run, and starts anew for
/// each run, so that macros keep nothing from one to the next.
struct Program {
    key: String,
    package: CompiledDynamicPackage,
}

impl<S> Host for Replay<'_, S> {
    type Program = Program;

    /// Each package that is mounted has its place in the program that is running
    /// already, so the macros keep the mounts of the package they are in.
    fn entry(&self, _db: &ProjectDatabase, _package: SourceRoot) -> Option<Entry> {
        None
    }

    fn kept(&mut self, _key: &str) -> Option<Program> {
        None
    }

    fn build(
        &mut self,
        db: &ProjectDatabase,
        package: SourceRoot,
        world: &CheckedWorld<'_>,
        key: &str,
    ) -> Result<Program, String> {
        // It runs once.
        let package = link_dynamic_package(self.mounts, db, package, world, OptLevel::Zero)
            .map_err(|errors| message(&errors))?;
        Ok(Program {
            key: key.to_string(),
            package,
        })
    }

    fn run(
        &mut self,
        program: &Program,
        _folder: &Path,
        requests: &str,
    ) -> Result<Answers, String> {
        let asked = format!("{}{requests}", program.key);
        if let Some((_, answer)) = (self.runs.answers.iter()).find(|(other, _)| *other == asked) {
            let answers = read_answers(answer)?;
            return Ok(Answers {
                answers,
                error: None,
            });
        }
        let package = (self.emit)(program.package.clone()).map_err(|errors| message(&errors))?;
        self.step = Some(MacroStep {
            program: program.key.clone(),
            package,
            requests: requests.to_string(),
        });
        Err("it has not run yet".to_string())
    }

    fn is_stopped(&self) -> bool {
        self.step.is_some()
    }
}

fn message(errors: &[UnitDiagnostic]) -> String {
    let errors: Vec<&str> = errors.iter().map(|error| &*error.message).collect();
    errors.join("; ")
}
