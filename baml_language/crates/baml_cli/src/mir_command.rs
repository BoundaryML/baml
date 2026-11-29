//! `baml mir`: print the MIR of a project, a file, a package or a snippet.
//!
//! A debugging aid for compiler work, hidden from `--help`. Its text is not a
//! stable format: it changes whenever MIR or its printer does.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    path::{Path, PathBuf},
};

use anyhow::Result;
use baml_db::{
    CheckedWorld, ProjectDatabase, ProjectDiagnostics, SourceRoot, SourceRootKind,
    baml_compiler2_hir::{
        contributions::Definition,
        item_data::{file_functions, file_lets},
        package::world_roots,
    },
    baml_compiler2_hir_ty::render::Viewpoint,
    baml_compiler2_mir::{
        BinOp, CellId, Constant, IntrinsicOp, MirFunction, MirFunctionBody, MirFunctionKind,
        Operand, OptLevel, Place, Rule, RuntimeTy, Rvalue, ShortCircuitKind, StatementKind,
        Subject, Terminator, Violation, count_violations, definition_display_name, lower_function,
        lower_global_initializer, lower_package_init, pretty::display_function,
    },
};
use baml_type::Literal;
use clap::{Args, ValueEnum};

use crate::{
    ExitCode,
    output::{Command, CommandContext, Outcome, Report, Style},
};

/// Print the MIR of BAML code.
#[derive(Args, Debug)]
#[command(after_long_help = "\
The output is a debugging aid, not a stable format.

Examples:
  Print the MIR of one file:
    baml mir probe.baml --opt O0

  Print one standard library function:
    baml mir --package baml --function Array.push

  Count MIR constructs over every package:
    baml mir --all-packages --stats --opt O0

  Count the sites that break each MIR contract rule:
    baml mir --all-packages --verify --opt O0")]
pub struct MirArgs {
    /// A project directory or one `.baml` file. Defaults to the nearest project.
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,

    /// A snippet instead of a path, wrapped the way `baml run -e` wraps one.
    #[arg(short = 'e', long = "expression", allow_hyphen_values = true)]
    pub expression: Option<String>,

    /// Only these functions and globals: a qualified name, or a suffix of one.
    #[arg(long = "function", value_name = "NAME")]
    pub functions: Vec<String>,

    /// Only this package; `baml` for the standard library's core.
    #[arg(long, value_name = "NAME", conflicts_with = "all_packages")]
    pub package: Option<String>,

    /// Every package of the program, the standard library included.
    #[arg(long)]
    pub all_packages: bool,

    /// The optimization level to lower at.
    #[arg(long, value_enum, default_value_t = MirOpt::O2)]
    pub opt: MirOpt,

    /// Print counts of MIR constructs instead of bodies.
    #[arg(long)]
    pub stats: bool,

    /// Run the MIR verifier and print, per rule, how many sites break it
    /// (and which, unless a whole standard library package is counted).
    #[arg(long, conflicts_with = "stats")]
    pub verify: bool,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MirOpt {
    #[value(name = "O0")]
    O0,
    #[value(name = "O1")]
    O1,
    #[value(name = "O2")]
    O2,
}

impl From<MirOpt> for OptLevel {
    fn from(opt: MirOpt) -> Self {
        match opt {
            MirOpt::O0 => OptLevel::Zero,
            MirOpt::O1 => OptLevel::One,
            MirOpt::O2 => OptLevel::Two,
        }
    }
}

/// What a run of the command produced.
enum Dump {
    /// The source has errors: their rendering, for stderr.
    Refused(String),
    /// The MIR text, and one message per body lowering failed on.
    Printed {
        text: String,
        compiler_bugs: Vec<String>,
    },
}

/// The printed MIR or counts. JSON is the text as one string.
#[derive(Debug, serde::Serialize)]
#[serde(transparent)]
pub(crate) struct MirText(String);

impl Report for MirText {
    fn text(&self, out: &mut dyn std::io::Write, _style: &Style) -> std::io::Result<()> {
        out.write_all(self.0.as_bytes())
    }

    fn is_silent(&self) -> bool {
        self.0.is_empty()
    }
}

impl Command for MirArgs {
    type Output = MirText;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<MirText>> {
        #[expect(
            clippy::print_stderr,
            reason = "diagnostics and compiler bugs are the command's error output"
        )]
        match self.dump(cx.project_dir.as_deref())? {
            Dump::Refused(diagnostics) => {
                eprintln!("{diagnostics}");
                Ok(Outcome::new(MirText(String::new()), ExitCode::Failure))
            }
            Dump::Printed {
                text,
                compiler_bugs,
            } => {
                for bug in &compiler_bugs {
                    eprintln!("{bug}");
                }
                let status = if compiler_bugs.is_empty() {
                    ExitCode::Success
                } else {
                    ExitCode::Failure
                };
                Ok(Outcome::new(MirText(text), status))
            }
        }
    }
}

impl MirArgs {
    fn dump(&self, project_dir: Option<&Path>) -> Result<Dump> {
        let (db, package) = self.load(project_dir)?;
        let diagnostics = ProjectDiagnostics::collect(&db);
        if let Err(refused) = CheckedWorld::check(&diagnostics, package) {
            return Ok(Dump::Refused(
                crate::check_command::render_project_diagnostics(&db, refused.errors()),
            ));
        }

        let roots = self.roots(&db, package)?;
        let opt = OptLevel::from(self.opt);
        let mut printer = Printer {
            db: &db,
            opt,
            text: String::new(),
            compiler_bugs: Vec::new(),
            stats: self.stats.then(Stats::default),
            verification: self.verify.then(Verification::default),
            matched: 0,
        };
        for &root in &roots {
            if roots.len() > 1 && !self.stats && !self.verify {
                let _ = writeln!(
                    printer.text,
                    "// package {}\n",
                    Viewpoint::canonical(&db).display_package(root)
                );
            }
            let files = db.root_files(root);
            for &file in &files {
                for &function in file_functions(&db, file) {
                    let name = definition_display_name(&db, Definition::Function(function));
                    if self.selects(&name) {
                        printer.function(&name, function);
                    }
                }
            }
            for &file in &files {
                for &binding in file_lets(&db, file) {
                    let name = definition_display_name(&db, Definition::Let(binding));
                    if self.selects(&name) {
                        printer.global(&name, binding);
                    }
                }
            }
            printer.package_init(root, &|name| self.selects(name));
        }
        if !self.functions.is_empty() && printer.matched == 0 {
            crate::usage_bail!(
                "no function or global matches {}",
                self.functions.join(", ")
            );
        }
        let Printer {
            mut text,
            compiler_bugs,
            stats,
            verification,
            ..
        } = printer;
        if let Some(stats) = stats {
            text = stats.render();
        }
        if let Some(verification) = verification {
            // A whole standard library package breaks rules at thousands
            // of sites; its counts are the point there, not the list.
            let whole_standard_library = self.functions.is_empty()
                && roots
                    .iter()
                    .any(|root| root.kind(&db) == SourceRootKind::Stdlib);
            text = verification.render(!whole_standard_library);
        }
        Ok(Dump::Printed {
            text,
            compiler_bugs,
        })
    }

    /// The database and the package the command is about, loaded the way
    /// `run` loads a project, a standalone file or an `-e` expression.
    fn load(&self, project_dir: Option<&Path>) -> Result<(ProjectDatabase, SourceRoot)> {
        if self.path.is_some() && project_dir.is_some() {
            crate::usage_bail!("`PATH` and `--project-dir` both name the sources; pass one.");
        }
        let file = self
            .path
            .as_deref()
            .filter(|path| path.is_file() || path.extension().is_some_and(|ext| ext == "baml"));
        let project_dir = match file {
            Some(_) => None,
            None => self.path.as_deref().or(project_dir),
        };
        if let Some(source) = &self.expression {
            let body = crate::run_command::load_expression_source(source)?;
            let loaded = crate::run_command::expression_db(file, project_dir, &body)?;
            return Ok((loaded.db, loaded.package));
        }
        if let Some(file) = file {
            let source = crate::run_command::load_standalone_source(file)?;
            return Ok((source.db, source.package));
        }
        // Outside any project the standard library is still a program to
        // print with `--package` or `--all-packages`.
        let project = crate::project_load::load_project_or_default(project_dir)?;
        if project.files.is_empty() && self.package.is_none() && !self.all_packages {
            anyhow::bail!("no `.baml` files found in {}", project.root().display());
        }
        Ok((project.db, project.package))
    }

    /// The packages to print, in the program's own order.
    fn roots(&self, db: &ProjectDatabase, package: SourceRoot) -> Result<Vec<SourceRoot>> {
        let world = world_roots(db, package);
        if self.all_packages {
            return Ok(world.clone());
        }
        let Some(name) = &self.package else {
            return Ok(vec![package]);
        };
        let viewpoint = Viewpoint::canonical(db);
        let chosen: Vec<SourceRoot> = world
            .iter()
            .copied()
            .filter(|&root| viewpoint.display_package(root) == name.as_str())
            .collect();
        if chosen.is_empty() {
            let names: Vec<_> = world
                .iter()
                .map(|&root| viewpoint.display_package(root).into_owned())
                .collect();
            crate::usage_bail!(
                "no package named `{name}`; the program's packages are {}",
                names.join(", ")
            );
        }
        Ok(chosen)
    }

    /// Whether `--function` lets the item named `name` through.
    fn selects(&self, name: &str) -> bool {
        self.functions.is_empty()
            || self.functions.iter().any(|wanted| {
                name == wanted
                    || name
                        .strip_suffix(wanted.as_str())
                        .is_some_and(|prefix| prefix.ends_with('.'))
            })
    }
}

struct Printer<'a> {
    db: &'a ProjectDatabase,
    opt: OptLevel,
    text: String,
    compiler_bugs: Vec<String>,
    stats: Option<Stats>,
    verification: Option<Verification>,
    matched: usize,
}

impl Printer<'_> {
    fn function(
        &mut self,
        name: &str,
        function: baml_db::baml_compiler2_hir::loc::FunctionLoc<'_>,
    ) {
        self.matched += 1;
        let db = self.db;
        let opt = self.opt;
        let lowered =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                match lower_function(db, function, opt) {
                    Ok(mir) => {
                        if let Some(verification) = &mut self.verification {
                            verification.function_tree(db, mir);
                        } else if let Some(stats) = &mut self.stats {
                            stats.functions += 1;
                            stats.function_tree(mir, false);
                        } else {
                            self.text.push_str(&display_function(db, mir));
                            self.text.push('\n');
                        }
                        Ok(())
                    }
                    Err(error) => Err(error.to_string()),
                }
            }));
        self.report(name, lowered);
    }

    fn global(&mut self, name: &str, binding: baml_db::baml_compiler2_hir::loc::LetLoc<'_>) {
        self.matched += 1;
        let db = self.db;
        let opt = self.opt;
        let lowered =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || match lower_global_initializer(db, binding, opt) {
                    Ok(mir) => {
                        if let Some(verification) = &mut self.verification {
                            verification.function_tree(db, mir);
                        } else if let Some(stats) = &mut self.stats {
                            stats.initializers += 1;
                            stats.function_tree(mir, false);
                        } else {
                            self.text.push_str(&display_function(db, mir));
                            self.text.push('\n');
                        }
                        Ok(())
                    }
                    Err(error) => Err(error.to_string()),
                },
            ));
        self.report(name, lowered);
    }

    /// The package's `$init`, when it has globals and `selects` lets its
    /// name through.
    fn package_init(&mut self, root: SourceRoot, selects: &dyn Fn(&str) -> bool) {
        let db = self.db;
        let lowered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            lower_package_init(db, root)
        }));
        let init = match lowered {
            Ok(Ok(None)) => return,
            Ok(Ok(Some(init))) => init,
            failed => {
                let name = format!("{}.$init", Viewpoint::canonical(db).display_package(root));
                if selects(&name) {
                    self.matched += 1;
                    let failed = failed
                        .map(|lowered| lowered.as_ref().map(|_| ()).map_err(ToString::to_string));
                    self.report(&name, failed);
                }
                return;
            }
        };
        let name = init.identity.display_name(db);
        if !selects(&name) {
            return;
        }
        self.matched += 1;
        if let Some(verification) = &mut self.verification {
            verification.function_tree(db, init);
        } else if let Some(stats) = &mut self.stats {
            stats.package_inits += 1;
            stats.function_tree(init, false);
        } else {
            self.text.push_str(&display_function(db, init));
            self.text.push('\n');
        }
        self.report(&name, Ok(Ok(())));
    }

    /// Records a body lowering refused or panicked on. Lowering runs only
    /// on checked code, so either is a compiler bug.
    fn report(&mut self, name: &str, lowered: std::thread::Result<Result<(), String>>) {
        if let Some(verification) = &mut self.verification {
            for (function, message) in verification.structural.drain(..) {
                self.compiler_bugs.push(format!(
                    "internal compiler error: the MIR of `{function}` fails the verifier: \
                     {message}"
                ));
                verification.structural_failures += 1;
            }
        }
        let message = match lowered {
            Ok(Ok(())) => return,
            Ok(Err(message)) => message,
            Err(panic) => panic_message(&*panic).map_or_else(
                || "panicked".to_string(),
                |message| format!("panicked: {message}"),
            ),
        };
        if let Some(stats) = &mut self.stats {
            stats.lowering_failures += 1;
        }
        if let Some(verification) = &mut self.verification {
            verification.lowering_failures += 1;
        }
        self.compiler_bugs.push(format!(
            "internal compiler error: lowering `{name}` to MIR failed: {message}"
        ));
    }
}

/// A caught panic's message.
fn panic_message(panic: &(dyn std::any::Any + Send)) -> Option<String> {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_string()))
}

/// The most sites listed per rule.
const SITES_PER_RULE: usize = 20;

/// What `--verify` found: per contract rule, the sites that break it and
/// those it cannot judge, and the bodies the structural verifier rejects.
#[derive(Default)]
struct Verification {
    bodies: usize,
    lowering_failures: usize,
    /// Bodies the structural verifier panicked on, not yet reported.
    structural: Vec<(String, String)>,
    structural_failures: usize,
    violations: BTreeMap<Rule, Vec<(String, Violation)>>,
    unjudged: BTreeMap<Rule, usize>,
}

impl Verification {
    fn function_tree(&mut self, db: &ProjectDatabase, function: &MirFunction<'_>) {
        self.check(db, Subject::Function(function));
        for lambda in &function.lambdas {
            self.function_tree(db, lambda);
        }
    }

    fn check(&mut self, db: &ProjectDatabase, subject: Subject<'_, '_>) {
        self.bodies += 1;
        // The structural rules assert; a failure is a compiler bug, reported
        // with the function's name once the body is done.
        if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            baml_db::baml_compiler2_mir::verify(db, subject);
        })) {
            let Subject::Function(function) = subject;
            let name = function.identity.display_name(db);
            self.structural.push((
                name,
                panic_message(&*panic).unwrap_or_else(|| "panicked".to_string()),
            ));
            // The contract rules assume well-formed MIR: counting them over a
            // body the structural rules reject could panic too.
            return;
        }
        let report = count_violations(db, subject);
        for violation in report.violations {
            self.violations
                .entry(violation.rule)
                .or_default()
                .push((report.function.clone(), violation));
        }
        for violation in report.unjudged {
            *self.unjudged.entry(violation.rule).or_default() += 1;
        }
    }

    fn render(&self, with_sites: bool) -> String {
        let mut text = String::new();
        let _ = writeln!(text, "bodies verified        {:>7}", self.bodies);
        let _ = writeln!(text, "lowering failures      {:>7}", self.lowering_failures);
        let _ = writeln!(
            text,
            "structural failures    {:>7}  (rules 1 to 15, asserted)",
            self.structural_failures
        );
        let _ = writeln!(text);
        let width = Rule::ALL
            .iter()
            .map(|rule| rule.name().len())
            .max()
            .unwrap_or(0);
        let _ = writeln!(
            text,
            "{:<width$}  {:>7}  {:>10}",
            "rule", "sites", "not judged"
        );
        for rule in Rule::ALL {
            let sites = self.violations.get(&rule).map_or(0, Vec::len);
            let unjudged = self.unjudged.get(&rule).copied().unwrap_or(0);
            let _ = writeln!(text, "{:<width$}  {sites:>7}  {unjudged:>10}", rule.name());
        }
        let _ = writeln!(text);
        for rule in Rule::ALL {
            let _ = writeln!(text, "{:<width$}  {}", rule.name(), rule.statement());
        }
        if !with_sites {
            return text;
        }
        for (rule, sites) in &self.violations {
            let _ = writeln!(text, "\n{} ({} sites)", rule.name(), sites.len());
            for (function, violation) in sites.iter().take(SITES_PER_RULE) {
                let _ = writeln!(
                    text,
                    "  {function} {}: {}",
                    violation.site, violation.detail
                );
            }
            if sites.len() > SITES_PER_RULE {
                let _ = writeln!(text, "  ... and {} more", sites.len() - SITES_PER_RULE);
            }
        }
        text
    }
}

/// Counts of the MIR constructs the compiler work is measured by, taken
/// from the lowered bodies and their declared local types.
#[derive(Default)]
struct Stats {
    functions: usize,
    lambdas: usize,
    initializers: usize,
    package_inits: usize,
    lowering_failures: usize,
    virtual_calls: BTreeMap<&'static str, usize>,
    make_virtual_function: usize,
    short_circuits: BTreeMap<&'static str, usize>,
    omitted: usize,
    omitted_compares: usize,
    intrinsics: BTreeMap<&'static str, usize>,
    intrinsics_with_omitted: usize,
    unknown_return: usize,
    unknown_named: usize,
    unknown_temporaries: usize,
    literal_locals: usize,
    retyping_copies: usize,
    binary_ops: BTreeMap<(String, &'static str, &'static str), usize>,
    unary_ops: BTreeMap<(String, &'static str), usize>,
}

impl Stats {
    fn function_tree(&mut self, function: &MirFunction<'_>, is_lambda: bool) {
        if is_lambda {
            self.lambdas += 1;
        }
        if let MirFunctionKind::Bytecode(body) = &function.kind {
            self.body(body, function.arity);
        }
        for lambda in &function.lambdas {
            self.function_tree(lambda, true);
        }
    }

    fn body(&mut self, body: &MirFunctionBody<'_>, arity: usize) {
        for (index, local) in body.locals.iter().enumerate() {
            match &local.ty {
                RuntimeTy::Unknown if index == 0 => self.unknown_return += 1,
                RuntimeTy::Unknown if index <= arity || local.name.is_some() => {
                    self.unknown_named += 1;
                }
                RuntimeTy::Unknown => self.unknown_temporaries += 1,
                RuntimeTy::Literal(..) | RuntimeTy::EnumVariant(..) => self.literal_locals += 1,
                _ => {}
            }
        }
        for block in &body.blocks {
            for statement in &block.statements {
                match &statement.kind {
                    StatementKind::Assign { destination, value } => {
                        self.rvalue(body, destination, value);
                    }
                    StatementKind::Intrinsic { op, args } => {
                        *self.intrinsics.entry(intrinsic_name(*op)).or_default() += 1;
                        let omitted = args.iter().filter(|arg| is_omitted(arg)).count();
                        self.omitted += omitted;
                        if omitted > 0 {
                            self.intrinsics_with_omitted += 1;
                        }
                    }
                    StatementKind::VirtualFieldStore {
                        receiver, value, ..
                    } => self.operands([receiver, value]),
                    StatementKind::StoreGlobal { value, .. } => self.operands([value]),
                    StatementKind::Drop(_)
                    | StatementKind::FreshCell { .. }
                    | StatementKind::Nop => {}
                }
            }
            if let Some(terminator) = &block.terminator {
                self.terminator(body, terminator);
            }
        }
    }

    fn rvalue(&mut self, body: &MirFunctionBody<'_>, destination: &Place, value: &Rvalue<'_>) {
        match value {
            Rvalue::Use(operand) => {
                if let (
                    Place::Local(to),
                    Operand::Copy(Place::Local(from)) | Operand::Move(Place::Local(from)),
                ) = (destination, operand)
                    && body.local(*to).ty != body.local(*from).ty
                {
                    self.retyping_copies += 1;
                }
                self.operands([operand]);
            }
            Rvalue::BinaryOp { op, left, right } => {
                if matches!(op, BinOp::Eq | BinOp::Ne) && (is_omitted(left) || is_omitted(right)) {
                    self.omitted_compares += 1;
                }
                let key = (
                    op.to_string(),
                    operand_kind(body, left),
                    operand_kind(body, right),
                );
                *self.binary_ops.entry(key).or_default() += 1;
                self.operands([left, right]);
            }
            Rvalue::UnaryOp { op, operand } => {
                let key = (
                    op.to_string().trim().to_string(),
                    operand_kind(body, operand),
                );
                *self.unary_ops.entry(key).or_default() += 1;
                self.operands([operand]);
            }
            Rvalue::ConcatStrings(operands) | Rvalue::Array(_, operands) => {
                self.operands(operands);
            }
            Rvalue::Map(_, _, entries) => {
                for (key, value) in entries {
                    self.operands([key, value]);
                }
            }
            Rvalue::Aggregate { fields, .. } => self.operands(fields),
            Rvalue::IsType { operand, .. }
            | Rvalue::IsTypeTag { operand, .. }
            | Rvalue::SatisfiesBound { ty: operand, .. }
            | Rvalue::MakeBoundMethod {
                receiver: operand, ..
            }
            | Rvalue::MakeVirtualBoundMethod {
                receiver: operand, ..
            }
            | Rvalue::VirtualFieldAccess {
                receiver: operand, ..
            }
            | Rvalue::MakeGenericFunctionFromValue { value: operand, .. } => {
                self.operands([operand]);
            }
            Rvalue::MakeClosure { captures, .. } => self.operands(captures),
            Rvalue::MakeVirtualFunction { type_args, .. } => {
                self.make_virtual_function += 1;
                self.operands(type_args);
            }
            Rvalue::TraceHookSettings { .. }
            | Rvalue::Uint8Array(_)
            | Rvalue::Discriminant(_)
            | Rvalue::TypeTag(_)
            | Rvalue::Len(_)
            | Rvalue::IsOmitted(_)
            | Rvalue::Take(_)
            | Rvalue::MakeGenericFunction { .. }
            | Rvalue::LoadType(_)
            | Rvalue::CurrentPackage => {}
        }
    }

    fn terminator(&mut self, body: &MirFunctionBody<'_>, terminator: &Terminator<'_>) {
        match terminator {
            Terminator::VirtualCall {
                args,
                ntypeargs,
                self_arg,
                ..
            } => {
                let kind = args
                    .get(ntypeargs + self_arg)
                    .map_or("other", |operand| dispatch_kind(body, operand));
                *self.virtual_calls.entry(kind).or_default() += 1;
                self.operands(args);
            }
            Terminator::Call { callee, args, .. } | Terminator::CallValue { callee, args, .. } => {
                self.operands([callee]);
                self.operands(args);
            }
            Terminator::ShortCircuit { operand, kind, .. } => {
                let kind = match kind {
                    ShortCircuitKind::And => "&&",
                    ShortCircuitKind::Or => "||",
                    ShortCircuitKind::Coalesce => "??",
                };
                *self.short_circuits.entry(kind).or_default() += 1;
                self.operands([operand]);
            }
            Terminator::Branch {
                condition: operand, ..
            }
            | Terminator::NarrowBind {
                source: operand, ..
            }
            | Terminator::Switch {
                discriminant: operand,
                ..
            }
            | Terminator::Spawn { plan: operand, .. }
            | Terminator::AwaitAny {
                futures: operand, ..
            }
            | Terminator::Throw { value: operand } => self.operands([operand]),
            Terminator::Rethrow { value, context } => self.operands([value, context]),
            Terminator::Goto { .. }
            | Terminator::Return
            | Terminator::Unreachable
            | Terminator::Await { .. } => {}
        }
    }

    fn operands<'o, 'db: 'o>(&mut self, operands: impl IntoIterator<Item = &'o Operand<'db>>) {
        self.omitted += operands
            .into_iter()
            .filter(|operand| is_omitted(operand))
            .count();
    }

    fn render(&self) -> String {
        let mut rows: Vec<(String, usize)> = Vec::new();
        let mut row = |label: &str, count: usize| rows.push((label.to_string(), count));
        row("functions", self.functions);
        row("lambdas", self.lambdas);
        row("global initializers", self.initializers);
        row("package $init functions", self.package_inits);
        row("lowering failures", self.lowering_failures);
        row("virtual_call", self.virtual_calls.values().sum());
        for kind in DISPATCH_KINDS {
            row(
                &format!("  dispatch operand declared {kind}"),
                self.virtual_calls.get(kind).copied().unwrap_or(0),
            );
        }
        row("make_virtual_function", self.make_virtual_function);
        row("short_circuit", self.short_circuits.values().sum());
        for kind in ["&&", "||", "??"] {
            row(
                &format!("  {kind}"),
                self.short_circuits.get(kind).copied().unwrap_or(0),
            );
        }
        row("<omitted> operands", self.omitted);
        row("  in == or != compares", self.omitted_compares);
        row("intrinsic statements", self.intrinsics.values().sum());
        for (name, count) in &self.intrinsics {
            row(&format!("  {name}"), *count);
        }
        row("  with an <omitted> operand", self.intrinsics_with_omitted);
        row(
            "unknown locals",
            self.unknown_return + self.unknown_named + self.unknown_temporaries,
        );
        row("  return place", self.unknown_return);
        row("  parameters and named locals", self.unknown_named);
        row("  compiler temporaries", self.unknown_temporaries);
        row("literal-typed locals", self.literal_locals);
        row(
            "copies between differently typed locals",
            self.retyping_copies,
        );
        row("binary operators", self.binary_ops.values().sum());
        for ((op, left, right), count) in sorted_by_count(&self.binary_ops) {
            row(&format!("  {left} {op} {right}"), count);
        }
        row("unary operators", self.unary_ops.values().sum());
        for ((op, operand), count) in sorted_by_count(&self.unary_ops) {
            row(&format!("  {op} {operand}"), count);
        }

        let width = rows.iter().map(|(label, _)| label.len()).max().unwrap_or(0);
        let mut text = String::new();
        for (label, count) in rows {
            let _ = writeln!(text, "{label:<width$}  {count:>7}");
        }
        text
    }
}

/// The kinds a virtual call's dispatch operand can be declared as.
const DISPATCH_KINDS: [&str; 8] = [
    "class",
    "interface",
    "type parameter",
    "union",
    "array/map",
    "primitive",
    "unknown",
    "other",
];

/// A map's entries, largest count first, then by key.
fn sorted_by_count<K: Clone + Ord>(counts: &BTreeMap<K, usize>) -> Vec<(K, usize)> {
    let mut entries: Vec<(K, usize)> = counts.iter().map(|(k, v)| (k.clone(), *v)).collect();
    entries.sort_by(|(left_key, left), (right_key, right)| {
        right.cmp(left).then_with(|| left_key.cmp(right_key))
    });
    entries
}

fn is_omitted(operand: &Operand<'_>) -> bool {
    matches!(operand, Operand::Constant(Constant::OmittedArg))
}

fn intrinsic_name(op: IntrinsicOp) -> &'static str {
    match op {
        IntrinsicOp::Log(_) => "log",
        IntrinsicOp::BindType(_) => "bind_type",
        IntrinsicOp::ApplyTraceHook => "apply_trace_hook",
        IntrinsicOp::BuiltinTraceHook(_) => "builtin_trace_hook",
    }
}

/// The declared type of the local an operand reads, when it reads one.
fn operand_ty<'b>(body: &'b MirFunctionBody<'_>, operand: &Operand<'_>) -> Option<&'b RuntimeTy> {
    match operand {
        Operand::Copy(place) | Operand::Move(place) => match place {
            Place::Local(local) | Place::Deref(CellId::Local(local)) => {
                Some(&body.local(*local).ty)
            }
            Place::Field { .. } | Place::Index { .. } | Place::Capture(_) | Place::Deref(_) => None,
        },
        Operand::Constant(_) => None,
    }
}

/// The kind of type a virtual call's dispatch operand is declared as.
fn dispatch_kind(body: &MirFunctionBody<'_>, operand: &Operand<'_>) -> &'static str {
    if let Operand::Constant(constant) = operand {
        return match constant {
            Constant::Int(_)
            | Constant::Bigint(_)
            | Constant::Float(_)
            | Constant::String(_)
            | Constant::Bool(_)
            | Constant::Null => "primitive",
            _ => "other",
        };
    }
    match operand_ty(body, operand) {
        Some(RuntimeTy::Class(..)) => "class",
        Some(RuntimeTy::Interface(..)) => "interface",
        Some(RuntimeTy::TypeVar(_) | RuntimeTy::AssociatedTypeProjection { .. }) => {
            "type parameter"
        }
        Some(RuntimeTy::Union(_)) => "union",
        Some(RuntimeTy::List(_) | RuntimeTy::Map { .. }) => "array/map",
        Some(
            RuntimeTy::Int
            | RuntimeTy::Bigint
            | RuntimeTy::Float
            | RuntimeTy::String
            | RuntimeTy::Bool
            | RuntimeTy::Null
            | RuntimeTy::Uint8Array
            | RuntimeTy::Literal(..),
        ) => "primitive",
        Some(RuntimeTy::Unknown) => "unknown",
        _ => "other",
    }
}

/// The kind of value an operator's operand is: its constant's, or its local's
/// declared type's.
fn operand_kind(body: &MirFunctionBody<'_>, operand: &Operand<'_>) -> &'static str {
    if let Operand::Constant(constant) = operand {
        return match constant {
            Constant::Int(_) => "int",
            Constant::Bigint(_) => "bigint",
            Constant::Float(_) => "float",
            Constant::String(_) => "string",
            Constant::Bool(_) => "bool",
            Constant::Null => "null",
            Constant::OmittedArg => "<omitted>",
            Constant::EnumVariant { .. } => "enum variant",
            Constant::Function(_)
            | Constant::GenericFunction { .. }
            | Constant::GlobalInitializer(_) => "function",
            Constant::GlobalItem(_) => "global",
        };
    }
    let Some(ty) = operand_ty(body, operand) else {
        return "place";
    };
    match ty {
        RuntimeTy::Int => "int",
        RuntimeTy::Bigint => "bigint",
        RuntimeTy::Float => "float",
        RuntimeTy::String => "string",
        RuntimeTy::Bool => "bool",
        RuntimeTy::Null => "null",
        RuntimeTy::Uint8Array => "uint8array",
        RuntimeTy::Literal(literal, _) => match literal {
            Literal::Int(_) => "int literal",
            Literal::Bigint(_) => "bigint literal",
            Literal::Float(_) => "float literal",
            Literal::String(_) => "string literal",
            Literal::Bool(_) => "bool literal",
        },
        RuntimeTy::Class(..) => "class",
        RuntimeTy::Interface(..) => "interface",
        RuntimeTy::Enum(_) => "enum",
        RuntimeTy::EnumVariant(..) => "enum variant",
        RuntimeTy::List(_) => "array",
        RuntimeTy::Map { .. } => "map",
        RuntimeTy::Union(_) => "union",
        RuntimeTy::Tuple(_) => "tuple",
        RuntimeTy::Function { .. } => "function",
        RuntimeTy::Future(..) => "future",
        RuntimeTy::TypeVar(_) => "type parameter",
        RuntimeTy::AssociatedTypeProjection { .. } => "projection",
        RuntimeTy::Unknown => "unknown",
        RuntimeTy::Never => "never",
        RuntimeTy::TypeAlias(_) => "alias",
        RuntimeTy::RustType | RuntimeTy::Type | RuntimeTy::Resource | RuntimeTy::PromptAst => {
            "opaque"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(path: &Path, functions: &[&str], stats: bool) -> MirArgs {
        MirArgs {
            path: Some(path.to_path_buf()),
            expression: None,
            functions: functions.iter().map(|name| (*name).to_string()).collect(),
            package: None,
            all_packages: false,
            opt: MirOpt::O0,
            stats,
            verify: false,
        }
    }

    fn dump(source: &str, functions: &[&str], stats: bool) -> Dump {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("probe.baml");
        std::fs::write(&file, source).unwrap();
        args(&file, functions, stats).dump(None).unwrap()
    }

    fn printed(dump: Dump) -> String {
        match dump {
            Dump::Printed {
                text,
                compiler_bugs,
            } => {
                assert!(compiler_bugs.is_empty(), "{compiler_bugs:?}");
                text
            }
            Dump::Refused(diagnostics) => panic!("refused:\n{diagnostics}"),
        }
    }

    #[test]
    fn prints_the_selected_function() {
        let text = printed(dump(
            "function add(a: int, b: int) -> int { a + b }\nfunction other() -> int { 1 }\n",
            &["add"],
            false,
        ));
        insta::assert_snapshot!(text, @r"
        fn user.add(a: int, b: int) -> int {
            // Locals:
            let _0: int // _0 // return
            let _1: int // a // param
            let _2: int // b // param

            bb0: {
                _0 = copy _1 + copy _2;
                goto -> bb1;
            }

            bb1: {
                return;
            }
        }
        ");
    }

    #[test]
    fn a_path_after_function_is_the_path() {
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            mir: MirArgs,
        }
        let cli = <Cli as clap::Parser>::try_parse_from([
            "mir",
            "--function",
            "main",
            "--function",
            "other",
            "some.baml",
        ])
        .unwrap();
        assert_eq!(cli.mir.path.as_deref(), Some(Path::new("some.baml")));
        assert_eq!(cli.mir.functions, ["main", "other"]);
    }

    #[test]
    fn a_checker_error_is_reported_not_lowered() {
        let Dump::Refused(diagnostics) = dump("function f() -> int { \"x\" }\n", &[], false) else {
            panic!("a program with a type error was lowered");
        };
        assert!(diagnostics.contains("mismatched types"), "{diagnostics}");
        assert!(!diagnostics.contains("PANICKED"), "{diagnostics}");
    }

    #[test]
    fn stats_count_the_lowered_constructs() {
        let text = printed(dump(
            "function f(a: int, b: int) -> bool { a == b && a < b }\n",
            &[],
            true,
        ));
        insta::assert_snapshot!(text, @r"
        functions                                         1
        lambdas                                           0
        global initializers                               0
        package $init functions                           0
        lowering failures                                 0
        virtual_call                                      0
          dispatch operand declared class                 0
          dispatch operand declared interface             0
          dispatch operand declared type parameter        0
          dispatch operand declared union                 0
          dispatch operand declared array/map             0
          dispatch operand declared primitive             0
          dispatch operand declared unknown               0
          dispatch operand declared other                 0
        make_virtual_function                             0
        short_circuit                                     1
          &&                                              1
          ||                                              0
          ??                                              0
        <omitted> operands                                0
          in == or != compares                            0
        intrinsic statements                              0
          with an <omitted> operand                       0
        unknown locals                                    0
          return place                                    0
          parameters and named locals                     0
          compiler temporaries                            0
        literal-typed locals                              0
        copies between differently typed locals           0
        binary operators                                  2
          int < int                                       1
          int == int                                      1
        unary operators                                   0
        ");
    }

    #[test]
    fn verify_counts_the_sites_that_break_each_rule() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("probe.baml");
        std::fs::write(&file, "function f(a: int?, b: int) -> int { a ?? b }\n").unwrap();
        let mut args = args(&file, &[], false);
        args.verify = true;
        let text = printed(args.dump(None).unwrap());
        let row = |rule: Rule| {
            text.lines()
                .find(|line| line.split_whitespace().next() == Some(rule.name()))
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|count| count.parse::<usize>().ok())
                .unwrap_or_else(|| panic!("no row for {}:\n{text}", rule.name()))
        };
        assert_eq!(row(Rule::ShortCircuit), 1, "{text}");
        assert!(
            text.contains("user.f bb0 terminator: short_circuit(Coalesce)"),
            "{text}"
        );
    }
}
