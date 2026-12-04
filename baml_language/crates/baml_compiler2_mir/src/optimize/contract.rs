//! The MIR contract: what a consumer may rely on beyond the structural
//! invariants `verify_mir` asserts, checked rule by rule.
//!
//! Each rule reports the sites that break it ([`count_violations`]) instead
//! of panicking, so the rules can be added before MIR obeys them and their
//! counts read as the work left. A rule becomes an assertion by answering
//! `true` from [`Rule::is_asserted`]: [`super::verify`] then panics on its
//! first site, wherever the verifier runs. Two rules are exceptions that the
//! optimizer's verifier runs never reach; [`Rule::is_asserted`] names them.
//!
//! Counting mode runs only when asked for; while no rule is asserted the
//! verifier never looks at these rules.

use baml_compiler2_hir::loc::LetLoc;
use baml_compiler2_hir_ty::render::Viewpoint;
use baml_type::{DeclName, FunctionParamTy, Literal, Ty};

use crate::{
    BlockId, CellId, Constant, Local, MirFunction, MirFunctionBody, MirFunctionId, MirFunctionKind,
    Operand, Place, RuntimeTy, Rvalue, StatementKind, Terminator, TyTemplate,
};

/// One rule of the contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rule {
    /// A dispatched call or method value names its implementation by a
    /// dispatch operand of an open type.
    DispatchOperand,
    /// `<omitted>` is only ever a call argument.
    OmittedOutsideCallArgument,
    /// Nothing compares against `<omitted>`.
    OmittedCompare,
    /// A function written in Rust has no defaulted parameter.
    RustFunctionDefault,
    /// A call that cannot return writes a `never` local and continues
    /// nowhere.
    NeverCall,
    /// Nothing reads a local declared `never`.
    NeverRead,
    /// A copy or move keeps its type.
    RetypingCopy,
    /// No compiler temporary is declared `unknown`.
    UnknownTemporary,
    /// `short_circuit` does not appear.
    ShortCircuit,
    /// An operator's operands share one primitive kind.
    OperandKind,
    /// Nothing compares against `null` with `==` or `!=`.
    NullCompare,
    /// No intrinsic statement has an `<omitted>` operand.
    IntrinsicOmitted,
    /// No inlined block holds what acts on the running frame.
    InlinedIntrinsic,
    /// The result of `Iterator.next` is never declared `unknown`.
    NextUnknown,
    /// A global's initializer returns the global's value type.
    InitializerType,
    /// `sys_op` does not appear.
    SysOp,
    /// A direct call passes its callee's whole frame as leading type
    /// arguments.
    TypeArguments,
}

impl Rule {
    /// Every rule, in the order a report lists them.
    pub const ALL: [Rule; 17] = [
        Rule::DispatchOperand,
        Rule::OmittedOutsideCallArgument,
        Rule::OmittedCompare,
        Rule::RustFunctionDefault,
        Rule::NeverCall,
        Rule::NeverRead,
        Rule::RetypingCopy,
        Rule::UnknownTemporary,
        Rule::ShortCircuit,
        Rule::OperandKind,
        Rule::NullCompare,
        Rule::IntrinsicOmitted,
        Rule::InlinedIntrinsic,
        Rule::NextUnknown,
        Rule::InitializerType,
        Rule::SysOp,
        Rule::TypeArguments,
    ];

    /// Whether the verifier asserts this rule. A rule is asserted once MIR
    /// obeys it everywhere: move it to the `true` arm.
    ///
    /// Two rules cannot be asserted this way, because the optimizer's
    /// verifier runs never reach them: `rust-function-default` only looks at
    /// builtin function declarations, and the optimizer never hands one to
    /// the verifier; `initializer-type` is skipped unless the global is
    /// attached to the initializer, and the optimizer's debug-mode call never
    /// attaches it. Asserting either also needs a verifier call that passes
    /// what it looks at.
    pub const fn is_asserted(self) -> bool {
        match self {
            Rule::DispatchOperand
            | Rule::OmittedOutsideCallArgument
            | Rule::OmittedCompare
            | Rule::RustFunctionDefault
            | Rule::NeverCall
            | Rule::NeverRead
            | Rule::RetypingCopy
            | Rule::UnknownTemporary
            | Rule::ShortCircuit
            | Rule::OperandKind
            | Rule::NullCompare
            | Rule::IntrinsicOmitted
            | Rule::InlinedIntrinsic
            | Rule::NextUnknown
            | Rule::InitializerType
            | Rule::SysOp
            | Rule::TypeArguments => false,
        }
    }

    /// The short name a report lists the rule by.
    pub const fn name(self) -> &'static str {
        match self {
            Rule::DispatchOperand => "dispatch-operand",
            Rule::OmittedOutsideCallArgument => "omitted-outside-call",
            Rule::OmittedCompare => "omitted-compare",
            Rule::RustFunctionDefault => "rust-function-default",
            Rule::NeverCall => "never-call",
            Rule::NeverRead => "never-read",
            Rule::RetypingCopy => "retyping-copy",
            Rule::UnknownTemporary => "unknown-temporary",
            Rule::ShortCircuit => "short-circuit",
            Rule::OperandKind => "operand-kind",
            Rule::NullCompare => "null-compare",
            Rule::IntrinsicOmitted => "intrinsic-omitted",
            Rule::InlinedIntrinsic => "inlined-intrinsic",
            Rule::NextUnknown => "next-unknown",
            Rule::InitializerType => "initializer-type",
            Rule::SysOp => "sys-op",
            Rule::TypeArguments => "type-arguments",
        }
    }

    /// What a site of this rule is, in one line.
    pub const fn statement(self) -> &'static str {
        match self {
            Rule::DispatchOperand => {
                "a dispatched call or method value whose dispatch operand is declared a class, \
                 a concrete type, or a union with such a member"
            }
            Rule::OmittedOutsideCallArgument => {
                "an `<omitted>` operand that is not a call argument"
            }
            Rule::OmittedCompare => "a `==` or `!=` against `<omitted>`",
            Rule::RustFunctionDefault => "a function written in Rust with a defaulted parameter",
            Rule::NeverCall => {
                "a call to a function returning `never` that writes a local of another type or \
                 continues to a block that is not `unreachable`"
            }
            Rule::NeverRead => "a read of a local declared `never`",
            Rule::RetypingCopy => "a copy or move between locals declared different types",
            Rule::UnknownTemporary => "a compiler temporary declared `unknown`",
            Rule::ShortCircuit => "a `short_circuit` terminator",
            Rule::OperandKind => {
                "an operator whose operands do not share one primitive kind, a `!` on a \
                 non-bool, or a `-` on a non-number"
            }
            Rule::NullCompare => "a `==` or `!=` against `null`",
            Rule::IntrinsicOmitted => "an intrinsic statement with an `<omitted>` operand",
            Rule::InlinedIntrinsic => {
                "an inlined block holding an intrinsic statement, `TraceHookSettings` or \
                 `CurrentPackage`"
            }
            Rule::NextUnknown => "an `Iterator.next` result declared `unknown`",
            Rule::InitializerType => {
                "a global initializer whose return place is not the global's value type"
            }
            Rule::SysOp => "a `sys_op` terminator",
            Rule::TypeArguments => {
                "a direct call whose leading type arguments are not its callee's frame"
            }
        }
    }
}

/// Where in a function a rule is broken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Site {
    /// The function as a whole.
    Function,
    /// A local's declaration.
    Local(Local),
    /// The `index`-th statement of `block`.
    Statement { block: BlockId, index: usize },
    /// The terminator of a block.
    Terminator(BlockId),
}

impl std::fmt::Display for Site {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Site::Function => f.write_str("function"),
            Site::Local(local) => write!(f, "{local}"),
            Site::Statement { block, index } => write!(f, "{block}[{index}]"),
            Site::Terminator(block) => write!(f, "{block} terminator"),
        }
    }
}

/// One site that breaks a rule, or that a rule cannot judge.
#[derive(Debug, Clone)]
pub struct Violation {
    pub rule: Rule,
    pub site: Site,
    /// What is at the site, for a reader.
    pub detail: String,
}

/// What counting the rules over one function found.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// The function's display name.
    pub function: String,
    /// Every site that breaks a rule.
    pub violations: Vec<Violation>,
    /// Sites a rule applies to but cannot judge from MIR alone (an operand
    /// whose type no declaration states), so the rule's count is a floor.
    pub unjudged: Vec<Violation>,
}

/// What the verifier checks: a function, or a global's initializer body.
#[derive(Debug, Clone, Copy)]
pub enum Subject<'a, 'db> {
    Function(&'a MirFunction<'db>),
    /// A global's initializer, and the global when it is known.
    Initializer {
        body: &'a MirFunctionBody<'db>,
        binding: Option<LetLoc<'db>>,
    },
}

impl<'a, 'db> Subject<'a, 'db> {
    /// The body, with its parameter count, when there is one.
    pub(super) fn body(&self) -> Option<(&'a MirFunctionBody<'db>, usize)> {
        match *self {
            Subject::Function(function) => match &function.kind {
                MirFunctionKind::Bytecode(body) => Some((body, function.arity)),
                MirFunctionKind::Builtin(_) => None,
            },
            Subject::Initializer { body, .. } => Some((body, 0)),
        }
    }

    fn display_name(&self, db: &dyn crate::Db) -> String {
        match self {
            Subject::Function(function) => function.identity.display_name(db),
            Subject::Initializer {
                binding: Some(binding),
                ..
            } => crate::definition_display_name(
                db,
                baml_compiler2_hir::contributions::Definition::Let(*binding),
            ),
            Subject::Initializer { binding: None, .. } => "$init_let._".to_string(),
        }
    }
}

/// Run every rule over `subject` and report the sites that break each, and
/// those a rule cannot judge. Never panics on a broken rule. Lambdas are
/// separate functions: count each.
pub fn count_violations(db: &dyn crate::Db, subject: Subject<'_, '_>) -> Report {
    let mut checker = Checker::new(db, &|_| true);
    checker.subject(subject);
    Report {
        function: subject.display_name(db),
        violations: checker.violations,
        unjudged: checker.unjudged,
    }
}

/// Panic on the first site of an [asserted](Rule::is_asserted) rule.
pub(super) fn assert_rules(db: &dyn crate::Db, subject: Subject<'_, '_>) {
    if !Rule::ALL.iter().any(|rule| rule.is_asserted()) {
        return;
    }
    let mut checker = Checker::new(db, &|rule| rule.is_asserted());
    checker.subject(subject);
    if let Some(violation) = checker.violations.first() {
        panic!(
            "{} at {} of MIR function {}: {}",
            violation.rule.statement(),
            violation.site,
            subject.display_name(db),
            violation.detail,
        );
    }
}

/// `ty` with the names of its function types' required parameters removed:
/// those are positional, and the checker does not count their names as part
/// of the type. Optional parameters are matched by name and keep theirs.
fn without_parameter_names(ty: &Ty<DeclName>) -> Ty<DeclName> {
    baml_type::unify::rewrite_ty(ty, &mut |node| match node {
        Ty::Function {
            params,
            ret,
            throws,
        } => Some(Ty::Function {
            params: params
                .iter()
                .map(|param| FunctionParamTy {
                    name: param.name.clone().filter(|_| param.is_optional()),
                    ty: without_parameter_names(&param.ty),
                    mode: param.mode,
                })
                .collect(),
            ret: Box::new(without_parameter_names(ret)),
            throws: Box::new(without_parameter_names(throws)),
        }),
        // Rebuilt member for member: `rewrite_ty` would also flatten and
        // deduplicate a union, which is not what this comparison is about.
        Ty::Union(members) => Some(Ty::Union(
            members.iter().map(without_parameter_names).collect(),
        )),
        _ => None,
    })
}

/// The primitive kind a value of a type is: a primitive, a literal of one,
/// or a union whose members are all one primitive or its literals. Only a
/// value's own type counts, never a container's elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperandKind {
    Int,
    Bigint,
    Float,
    String,
    Bool,
}

/// The [`OperandKind`] of `ty`, if it has one.
pub fn operand_kind(ty: &RuntimeTy) -> Option<OperandKind> {
    match ty {
        RuntimeTy::Int => Some(OperandKind::Int),
        RuntimeTy::Bigint => Some(OperandKind::Bigint),
        RuntimeTy::Float => Some(OperandKind::Float),
        RuntimeTy::String => Some(OperandKind::String),
        RuntimeTy::Bool => Some(OperandKind::Bool),
        RuntimeTy::Literal(literal, _) => Some(match literal {
            Literal::Int(_) => OperandKind::Int,
            Literal::Bigint(_) => OperandKind::Bigint,
            Literal::Float(_) => OperandKind::Float,
            Literal::String(_) => OperandKind::String,
            Literal::Bool(_) => OperandKind::Bool,
        }),
        RuntimeTy::Union(members) => {
            let mut kinds = members.iter().map(operand_kind);
            let first = kinds.next()??;
            kinds.all(|kind| kind == Some(first)).then_some(first)
        }
        _ => None,
    }
}

/// What a dispatch operand's declared type lets a dispatched call be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dispatch {
    /// An open set of types: an interface, a type parameter or projection,
    /// `unknown`, a function type, or a union of only those.
    Open,
    /// A class: one implementation, known statically.
    Class,
    /// Any other concrete type (a primitive, literal, enum, container, ...).
    Concrete,
    /// A union with a member that is not open.
    Union,
    /// A recursive alias, which the rule does not look through.
    Alias,
}

impl Dispatch {
    fn of_union(members: impl Iterator<Item = Dispatch>) -> Dispatch {
        let mut members = members.peekable();
        if members.peek().is_none() {
            return Dispatch::Concrete;
        }
        let mut all_open = true;
        for member in members {
            match member {
                Dispatch::Open => {}
                Dispatch::Alias => return Dispatch::Alias,
                _ => all_open = false,
            }
        }
        if all_open {
            Dispatch::Open
        } else {
            Dispatch::Union
        }
    }

    fn of_ty(ty: &RuntimeTy) -> Dispatch {
        match ty {
            RuntimeTy::Interface(..)
            | RuntimeTy::TypeVar(_)
            | RuntimeTy::AssociatedTypeProjection { .. }
            | RuntimeTy::Unknown
            | RuntimeTy::Function { .. } => Dispatch::Open,
            RuntimeTy::Class(..) => Dispatch::Class,
            RuntimeTy::Union(members) => Dispatch::of_union(members.iter().map(Dispatch::of_ty)),
            RuntimeTy::TypeAlias(_) => Dispatch::Alias,
            _ => Dispatch::Concrete,
        }
    }

    fn of_template(ty: &TyTemplate) -> Dispatch {
        match ty {
            TyTemplate::Interface(..)
            | TyTemplate::TypeArgRef(_)
            | TyTemplate::AssociatedTypeProjection { .. }
            | TyTemplate::Unknown
            | TyTemplate::Function { .. } => Dispatch::Open,
            TyTemplate::Class(..) => Dispatch::Class,
            TyTemplate::Union(members) => {
                Dispatch::of_union(members.iter().map(Dispatch::of_template))
            }
            TyTemplate::TypeAlias(_) => Dispatch::Alias,
            _ => Dispatch::Concrete,
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Dispatch::Open => "an open type",
            Dispatch::Class => "a class",
            Dispatch::Concrete => "a concrete type",
            Dispatch::Union => "a union with a member that is not open",
            Dispatch::Alias => "an alias",
        }
    }
}

struct Checker<'a> {
    db: &'a dyn crate::Db,
    viewpoint: Viewpoint<'a>,
    select: &'a dyn Fn(Rule) -> bool,
    violations: Vec<Violation>,
    unjudged: Vec<Violation>,
}

impl<'a> Checker<'a> {
    fn new(db: &'a dyn crate::Db, select: &'a dyn Fn(Rule) -> bool) -> Self {
        Self {
            db,
            viewpoint: Viewpoint::canonical(db),
            select,
            violations: Vec::new(),
            unjudged: Vec::new(),
        }
    }

    fn wants(&self, rule: Rule) -> bool {
        (self.select)(rule)
    }

    fn report(&mut self, rule: Rule, site: Site, detail: String) {
        self.violations.push(Violation { rule, site, detail });
    }

    fn cannot_judge(&mut self, rule: Rule, site: Site, detail: String) {
        self.unjudged.push(Violation { rule, site, detail });
    }

    fn render(&self, ty: &RuntimeTy) -> String {
        ty.map_heads(&mut |decl| self.viewpoint.wire_head(decl))
            .to_string()
    }

    fn render_template(&self, ty: &TyTemplate) -> String {
        ty.map_heads(&mut |decl| self.viewpoint.wire_head(decl))
            .to_string()
    }

    fn subject(&mut self, subject: Subject<'_, '_>) {
        match subject {
            Subject::Function(function) => self.function_declaration(function),
            Subject::Initializer {
                body,
                binding: Some(binding),
            } => self.initializer_type(body, binding),
            Subject::Initializer { binding: None, .. } => {}
        }
        if let Some((body, arity)) = subject.body() {
            self.body(body, arity);
        }
    }

    /// What a declaration breaks, apart from its body.
    fn function_declaration(&mut self, function: &MirFunction<'_>) {
        use baml_compiler2_ast::BuiltinKind;
        let (
            MirFunctionKind::Builtin(BuiltinKind::Vm | BuiltinKind::Io),
            MirFunctionId::Declared(declaration),
        ) = (&function.kind, &function.identity)
        else {
            return;
        };
        if !self.wants(Rule::RustFunctionDefault) {
            return;
        }
        let defaults =
            baml_compiler2_hir::signature::function_parameter_defaults(self.db, *declaration);
        let signature = baml_compiler2_hir::signature::function_signature(self.db, *declaration);
        for (param, default) in signature.params.iter().zip(&defaults.params) {
            if default.is_some() {
                self.report(
                    Rule::RustFunctionDefault,
                    Site::Function,
                    format!("parameter `{}` has a default", param.name),
                );
            }
        }
    }

    fn initializer_type(&mut self, body: &MirFunctionBody<'_>, binding: LetLoc<'_>) {
        if !self.wants(Rule::InitializerType) {
            return;
        }
        let Some(returned) = body.locals.first().map(|local| &local.ty) else {
            return;
        };
        let value_type = baml_compiler2_hir_ty::globals::global_value_type(self.db, binding)
            .and_then(|ty| RuntimeTy::try_from(&ty).ok());
        match value_type {
            Some(value_type)
                if without_parameter_names(value_type.as_ty())
                    != without_parameter_names(returned.as_ty()) =>
            {
                self.report(
                    Rule::InitializerType,
                    Site::Local(Local(0)),
                    format!(
                        "the return place is declared `{}`, the global `{}`",
                        self.render(returned),
                        self.render(&value_type),
                    ),
                );
            }
            Some(_) => {}
            None => self.cannot_judge(
                Rule::InitializerType,
                Site::Local(Local(0)),
                "the global's value type is not a run-time type".to_string(),
            ),
        }
    }

    fn body(&mut self, body: &MirFunctionBody<'_>, arity: usize) {
        if self.wants(Rule::UnknownTemporary) {
            for (index, local) in body.locals.iter().enumerate().skip(arity + 1) {
                if local.name.is_none() && matches!(local.ty, RuntimeTy::Unknown) {
                    self.report(
                        Rule::UnknownTemporary,
                        Site::Local(Local(index)),
                        "declared `unknown`".to_string(),
                    );
                }
            }
        }
        for block in &body.blocks {
            for (index, statement) in block.statements.iter().enumerate() {
                let site = Site::Statement {
                    block: block.id,
                    index,
                };
                let inlined = block.inline.is_some();
                self.statement(body, site, inlined, &statement.kind);
            }
            if let Some(terminator) = &block.terminator {
                self.terminator(body, Site::Terminator(block.id), terminator);
            }
        }
    }

    fn statement(
        &mut self,
        body: &MirFunctionBody<'_>,
        site: Site,
        inlined: bool,
        statement: &StatementKind<'_>,
    ) {
        for_each_statement_operand(statement, &mut |operand| {
            self.read(body, site, operand, false);
        });
        match statement {
            StatementKind::Assign { destination, value } => {
                self.assign(body, site, inlined, destination, value);
            }
            StatementKind::Intrinsic { op, args } => {
                if self.wants(Rule::IntrinsicOmitted) && args.iter().any(is_omitted) {
                    self.report(
                        Rule::IntrinsicOmitted,
                        site,
                        format!("intrinsic {op:?} has an `<omitted>` operand"),
                    );
                }
                if inlined && self.wants(Rule::InlinedIntrinsic) {
                    self.report(
                        Rule::InlinedIntrinsic,
                        site,
                        format!("intrinsic {op:?} in an inlined block"),
                    );
                }
            }
            StatementKind::VirtualFieldStore { .. }
            | StatementKind::Drop(_)
            | StatementKind::FreshCell { .. }
            | StatementKind::Nop => {}
        }
    }

    fn assign(
        &mut self,
        body: &MirFunctionBody<'_>,
        site: Site,
        inlined: bool,
        destination: &Place,
        value: &Rvalue<'_>,
    ) {
        match value {
            Rvalue::Use(Operand::Copy(Place::Local(from)) | Operand::Move(Place::Local(from))) => {
                if let Place::Local(to) = destination
                    && self.wants(Rule::RetypingCopy)
                {
                    let (to_ty, from_ty) = (&body.local(*to).ty, &body.local(*from).ty);
                    if to_ty != from_ty {
                        self.report(
                            Rule::RetypingCopy,
                            site,
                            format!(
                                "{to}: `{}` = {from}: `{}`",
                                self.render(to_ty),
                                self.render(from_ty)
                            ),
                        );
                    }
                }
            }
            Rvalue::BinaryOp { op, left, right } => {
                let compare = matches!(op, crate::BinOp::Eq | crate::BinOp::Ne);
                let is_null =
                    |operand: &Operand<'_>| matches!(operand, Operand::Constant(Constant::Null));
                if compare && (is_null(left) || is_null(right)) {
                    if self.wants(Rule::NullCompare) {
                        self.report(Rule::NullCompare, site, format!("`{op}` against `null`"));
                    }
                } else if compare && (is_omitted(left) || is_omitted(right)) {
                    if self.wants(Rule::OmittedCompare) {
                        self.report(
                            Rule::OmittedCompare,
                            site,
                            format!("`{op}` against `<omitted>`"),
                        );
                    }
                } else if self.wants(Rule::OperandKind) {
                    match (self.operand_ty(body, left), self.operand_ty(body, right)) {
                        (Some(left), Some(right)) => {
                            let kind = operand_kind(&left);
                            if kind.is_none() || kind != operand_kind(&right) {
                                self.report(
                                    Rule::OperandKind,
                                    site,
                                    format!(
                                        "`{}` {op} `{}`",
                                        self.render(&left),
                                        self.render(&right)
                                    ),
                                );
                            }
                        }
                        _ => self.cannot_judge(
                            Rule::OperandKind,
                            site,
                            format!("an operand of `{op}` has no declared type"),
                        ),
                    }
                }
            }
            Rvalue::UnaryOp { op, operand } => {
                let allowed: &[OperandKind] = match op {
                    crate::UnaryOp::Not => &[OperandKind::Bool],
                    crate::UnaryOp::Neg => {
                        &[OperandKind::Int, OperandKind::Float, OperandKind::Bigint]
                    }
                    crate::UnaryOp::Truthy => return,
                };
                if !self.wants(Rule::OperandKind) {
                    return;
                }
                match self.operand_ty(body, operand) {
                    Some(ty) => {
                        if !operand_kind(&ty).is_some_and(|kind| allowed.contains(&kind)) {
                            self.report(
                                Rule::OperandKind,
                                site,
                                format!("`{}` on `{}`", op.to_string().trim(), self.render(&ty)),
                            );
                        }
                    }
                    None => self.cannot_judge(
                        Rule::OperandKind,
                        site,
                        format!(
                            "the operand of `{}` has no declared type",
                            op.to_string().trim()
                        ),
                    ),
                }
            }
            Rvalue::MakeVirtualBoundMethod {
                receiver, method, ..
            } => self.dispatch_operand(body, site, "make_virtual_bound_method", method, receiver),
            Rvalue::MakeVirtualFunction {
                self_ty, method, ..
            } => {
                if self.wants(Rule::DispatchOperand) {
                    let dispatch = Dispatch::of_template(self_ty);
                    self.judge_dispatch(
                        site,
                        dispatch,
                        format!(
                            "make_virtual_function {method}: `Self` is `{}`, {}",
                            self.render_template(self_ty),
                            dispatch.describe()
                        ),
                    );
                }
            }
            Rvalue::TraceHookSettings { .. } | Rvalue::CurrentPackage
                if inlined && self.wants(Rule::InlinedIntrinsic) =>
            {
                let what = match value {
                    Rvalue::CurrentPackage => "CurrentPackage",
                    _ => "TraceHookSettings",
                };
                self.report(
                    Rule::InlinedIntrinsic,
                    site,
                    format!("{what} in an inlined block"),
                );
            }
            _ => {}
        }
    }

    fn terminator(&mut self, body: &MirFunctionBody<'_>, site: Site, terminator: &Terminator<'_>) {
        let call_args = match terminator {
            Terminator::Call { args, .. }
            | Terminator::VirtualCall { args, .. }
            | Terminator::SysOp { args, .. } => args.as_slice(),
            _ => &[],
        };
        for argument in call_args {
            self.read(body, site, argument, true);
        }
        for_each_terminator_operand(terminator, &mut |operand| {
            self.read(body, site, operand, false);
        });
        match terminator {
            Terminator::Call {
                callee,
                ntypeargs,
                destination,
                target,
                ..
            } => {
                self.type_arguments(site, callee, Some(*ntypeargs));
                self.never_call(body, site, callee, destination, *target);
            }
            Terminator::SysOp {
                callee,
                destination,
                target,
                ..
            } => {
                if self.wants(Rule::SysOp) {
                    self.report(Rule::SysOp, site, self.callee_name(callee));
                }
                self.type_arguments(site, callee, None);
                self.never_call(body, site, callee, destination, *target);
            }
            Terminator::VirtualCall {
                method,
                args,
                ntypeargs,
                self_arg,
                ..
            } => {
                match args.get(ntypeargs + self_arg) {
                    Some(operand) => {
                        self.dispatch_operand(body, site, "virtual_call", method, operand);
                    }
                    None => {
                        if self.wants(Rule::DispatchOperand) {
                            self.cannot_judge(
                                Rule::DispatchOperand,
                                site,
                                format!("virtual_call {method} has no dispatch operand"),
                            );
                        }
                    }
                }
                if self.wants(Rule::NextUnknown)
                    && let Some(("next", _, destination)) =
                        crate::iteration::unary_iteration_call(self.db, terminator)
                    && matches!(body.locals[destination].ty, RuntimeTy::Unknown)
                {
                    self.report(
                        Rule::NextUnknown,
                        site,
                        format!("{} is declared `unknown`", Local(destination)),
                    );
                }
            }
            Terminator::ShortCircuit { kind, .. } if self.wants(Rule::ShortCircuit) => {
                self.report(Rule::ShortCircuit, site, format!("short_circuit({kind:?})"));
            }
            _ => {}
        }
    }

    /// An operand read at `site`; `call_argument` when it is a call's.
    fn read(
        &mut self,
        body: &MirFunctionBody<'_>,
        site: Site,
        operand: &Operand<'_>,
        call_argument: bool,
    ) {
        match operand {
            Operand::Constant(Constant::OmittedArg) => {
                if !call_argument && self.wants(Rule::OmittedOutsideCallArgument) {
                    self.report(
                        Rule::OmittedOutsideCallArgument,
                        site,
                        "`<omitted>` operand".to_string(),
                    );
                }
            }
            Operand::Copy(place) | Operand::Move(place) => {
                if let Some(local) = place.base_local()
                    && matches!(body.local(local).ty, RuntimeTy::Never)
                    && self.wants(Rule::NeverRead)
                {
                    self.report(
                        Rule::NeverRead,
                        site,
                        format!("{place} reads {local}, declared `never`"),
                    );
                }
            }
            Operand::Constant(_) => {}
        }
    }

    fn dispatch_operand(
        &mut self,
        body: &MirFunctionBody<'_>,
        site: Site,
        what: &str,
        method: &str,
        operand: &Operand<'_>,
    ) {
        if !self.wants(Rule::DispatchOperand) {
            return;
        }
        match self.operand_ty(body, operand) {
            Some(ty) => {
                let dispatch = Dispatch::of_ty(&ty);
                self.judge_dispatch(
                    site,
                    dispatch,
                    format!(
                        "{what} {method}: dispatch operand {} is declared `{}`, {}",
                        operand_text(operand),
                        self.render(&ty),
                        dispatch.describe()
                    ),
                );
            }
            None => self.cannot_judge(
                Rule::DispatchOperand,
                site,
                format!(
                    "{what} {method}: dispatch operand {} has no declared type",
                    operand_text(operand)
                ),
            ),
        }
    }

    fn judge_dispatch(&mut self, site: Site, dispatch: Dispatch, detail: String) {
        match dispatch {
            Dispatch::Open => {}
            Dispatch::Alias => self.cannot_judge(Rule::DispatchOperand, site, detail),
            Dispatch::Class | Dispatch::Concrete | Dispatch::Union => {
                self.report(Rule::DispatchOperand, site, detail);
            }
        }
    }

    /// A direct call's leading type arguments against its callee's frame.
    /// `leading` is `None` for a `sys_op`, which passes them last.
    fn type_arguments(&mut self, site: Site, callee: &Operand<'_>, leading: Option<usize>) {
        if !self.wants(Rule::TypeArguments) {
            return;
        }
        let (function, baked) = match callee {
            Operand::Constant(Constant::Function(function)) => (*function, 0),
            Operand::Constant(Constant::GenericFunction { func, type_args }) => {
                (*func, type_args.len())
            }
            _ => return,
        };
        let frame = baml_compiler2_hir_ty::callable::callable_generic_frame(self.db, function)
            .params
            .len();
        let passed = leading.unwrap_or(0) + baked;
        if passed != frame {
            let how = match leading {
                Some(_) => "leading",
                None => "leading (sys_op passes them last)",
            };
            self.report(
                Rule::TypeArguments,
                site,
                format!(
                    "{} has a frame of {frame}, the call passes {passed} {how}",
                    self.callee_name(callee)
                ),
            );
        }
    }

    fn never_call(
        &mut self,
        body: &MirFunctionBody<'_>,
        site: Site,
        callee: &Operand<'_>,
        destination: &Place,
        target: BlockId,
    ) {
        if !self.wants(Rule::NeverCall) {
            return;
        }
        let returns_never = match callee {
            Operand::Constant(
                Constant::Function(function) | Constant::GenericFunction { func: function, .. },
            ) => matches!(
                baml_compiler2_hir_ty::callable::callable_signature(self.db, *function).return_type,
                baml_type::Ty::Never
            ),
            _ => matches!(
                self.operand_ty(body, callee),
                Some(RuntimeTy::Function { ret, .. }) if matches!(*ret, RuntimeTy::Never)
            ),
        };
        if !returns_never {
            return;
        }
        let writes_never = matches!(
            destination,
            Place::Local(local) if matches!(body.local(*local).ty, RuntimeTy::Never)
        );
        let continues = !matches!(body.block(target).terminator, Some(Terminator::Unreachable));
        if !writes_never || continues {
            let destination_ty = match destination {
                Place::Local(local) => self.render(&body.local(*local).ty),
                _ => "a place".to_string(),
            };
            self.report(
                Rule::NeverCall,
                site,
                format!(
                    "{} returns `never`; writes {destination}: `{destination_ty}`{}",
                    self.callee_name(callee),
                    if continues {
                        format!(", continues to {target}")
                    } else {
                        String::new()
                    }
                ),
            );
        }
    }

    fn callee_name(&self, callee: &Operand<'_>) -> String {
        match callee {
            Operand::Constant(
                Constant::Function(function) | Constant::GenericFunction { func: function, .. },
            ) => crate::function_display_name(self.db, *function),
            other => operand_text(other),
        }
    }

    /// The declared type of what `operand` reads, when a declaration says.
    fn operand_ty(&self, body: &MirFunctionBody<'_>, operand: &Operand<'_>) -> Option<RuntimeTy> {
        match operand {
            Operand::Copy(place) | Operand::Move(place) => self.place_ty(body, place),
            Operand::Constant(constant) => match constant {
                Constant::Int(_) => Some(RuntimeTy::Int),
                Constant::Bigint(_) => Some(RuntimeTy::Bigint),
                Constant::Float(_) => Some(RuntimeTy::Float),
                Constant::String(_) => Some(RuntimeTy::String),
                Constant::Bool(_) => Some(RuntimeTy::Bool),
                Constant::Null => Some(RuntimeTy::Null),
                Constant::OmittedArg
                | Constant::Function(_)
                | Constant::GlobalItem(_)
                | Constant::GenericFunction { .. }
                | Constant::EnumVariant { .. } => None,
            },
        }
    }

    /// The declared type of `place`: a local's, the value in a local's cell,
    /// a tuple element, an array element or map value, or a class field
    /// declared without the class's type parameters. `None` for a capture
    /// and anything reached through one.
    fn place_ty(&self, body: &MirFunctionBody<'_>, place: &Place) -> Option<RuntimeTy> {
        use baml_compiler2_hir_ty::layout;
        match place {
            Place::Local(local) | Place::Deref(CellId::Local(local)) => {
                Some(body.local(*local).ty.clone())
            }
            Place::Capture(_) | Place::Deref(CellId::Capture(_)) => None,
            Place::Index { base, .. } => match self.place_ty(body, base)? {
                RuntimeTy::List(element) => Some(*element),
                RuntimeTy::Map { value, .. } => Some(*value),
                RuntimeTy::Uint8Array => Some(RuntimeTy::Int),
                _ => None,
            },
            Place::Field { base, field } => match self.place_ty(body, base)? {
                RuntimeTy::Tuple(elements) => elements.get(*field).cloned(),
                RuntimeTy::Class(head, _) => {
                    let class = layout::class_ref_of(self.db, &head)?;
                    let (_, declared) = layout::class_fields(self.db, class)
                        .into_iter()
                        .nth(*field)?;
                    let generics = layout::class_generic_params(self.db, class);
                    let through_parameter = baml_type::contains_ty_where(
                        &declared,
                        &|ty| matches!(ty, baml_type::Ty::TypeVar(param) if generics.contains(param)),
                    );
                    if through_parameter {
                        return None;
                    }
                    RuntimeTy::try_from(&declared).ok()
                }
                _ => None,
            },
        }
    }
}

fn is_omitted(operand: &Operand<'_>) -> bool {
    matches!(operand, Operand::Constant(Constant::OmittedArg))
}

/// An operand as a reader names it: its place, or the kind of constant.
fn operand_text(operand: &Operand<'_>) -> String {
    match operand {
        Operand::Copy(place) | Operand::Move(place) => place.to_string(),
        Operand::Constant(constant) => match constant {
            Constant::Int(value) => format!("const {value}"),
            Constant::Bigint(value) => format!("const {value}n"),
            Constant::Float(value) => format!("const {value}"),
            Constant::String(value) => format!("const {value:?}"),
            Constant::Bool(value) => format!("const {value}"),
            Constant::Null => "const null".to_string(),
            Constant::OmittedArg => "const <omitted>".to_string(),
            Constant::Function(_) | Constant::GenericFunction { .. } => "a function".to_string(),
            Constant::GlobalItem(_) => "a global".to_string(),
            Constant::EnumVariant { .. } => "an enum variant".to_string(),
        },
    }
}

/// Every operand a statement reads.
fn for_each_statement_operand<'o, 'db>(
    statement: &'o StatementKind<'db>,
    f: &mut impl FnMut(&'o Operand<'db>),
) {
    match statement {
        StatementKind::Assign { value, .. } => match value {
            Rvalue::Use(operand)
            | Rvalue::UnaryOp { operand, .. }
            | Rvalue::IsType { operand, .. }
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
            | Rvalue::MakeGenericFunctionFromValue { value: operand, .. } => f(operand),
            Rvalue::BinaryOp { left, right, .. } => {
                f(left);
                f(right);
            }
            Rvalue::ConcatStrings(operands)
            | Rvalue::Array(_, operands)
            | Rvalue::Aggregate {
                fields: operands, ..
            }
            | Rvalue::MakeClosure {
                captures: operands, ..
            }
            | Rvalue::MakeVirtualFunction {
                type_args: operands,
                ..
            } => operands.iter().for_each(f),
            Rvalue::Map(_, _, entries) => {
                for (key, value) in entries {
                    f(key);
                    f(value);
                }
            }
            Rvalue::TraceHookSettings { .. }
            | Rvalue::Uint8Array(_)
            | Rvalue::Discriminant(_)
            | Rvalue::TypeTag(_)
            | Rvalue::Len(_)
            | Rvalue::MakeGenericFunction { .. }
            | Rvalue::LoadType { .. }
            | Rvalue::CurrentPackage => {}
        },
        StatementKind::Intrinsic { args, .. } => args.iter().for_each(f),
        StatementKind::VirtualFieldStore {
            receiver, value, ..
        } => {
            f(receiver);
            f(value);
        }
        StatementKind::Drop(_) | StatementKind::FreshCell { .. } | StatementKind::Nop => {}
    }
}

/// Every operand a terminator reads, apart from a call's arguments.
fn for_each_terminator_operand<'o, 'db>(
    terminator: &'o Terminator<'db>,
    f: &mut impl FnMut(&'o Operand<'db>),
) {
    match terminator {
        Terminator::Call { callee, .. } | Terminator::SysOp { callee, .. } => f(callee),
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
        | Terminator::Throw { value: operand }
        | Terminator::ShortCircuit { operand, .. } => f(operand),
        Terminator::Rethrow { value, context } => {
            f(value);
            f(context);
        }
        Terminator::VirtualCall { .. }
        | Terminator::Goto { .. }
        | Terminator::Return
        | Terminator::Unreachable
        | Terminator::Await { .. } => {}
    }
}
