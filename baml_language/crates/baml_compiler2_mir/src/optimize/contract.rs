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
    BlockId, Constant, Local, MirFunction, MirFunctionBody, MirFunctionId, MirFunctionKind,
    Operand, Place, RuntimeTy, Rvalue, StatementKind, Terminator, TyTemplate, TyTemplateInterface,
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
    /// An intrinsic statement's operands are its op's signature.
    IntrinsicSignature,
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
    pub const ALL: [Rule; 18] = [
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
        Rule::IntrinsicSignature,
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
            | Rule::TypeArguments
            | Rule::NextUnknown
            | Rule::NeverCall
            | Rule::NeverRead
            | Rule::IntrinsicOmitted
            | Rule::InlinedIntrinsic
            | Rule::IntrinsicSignature => true,
            Rule::OmittedOutsideCallArgument
            | Rule::OmittedCompare
            | Rule::RustFunctionDefault
            | Rule::RetypingCopy
            | Rule::UnknownTemporary
            | Rule::ShortCircuit
            | Rule::OperandKind
            | Rule::NullCompare
            | Rule::InitializerType
            | Rule::SysOp => false,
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
            Rule::IntrinsicSignature => "intrinsic-signature",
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
                "a dispatched call, method value or type-keyed reference that the dispatch \
                 decision names a function for or splits over a union"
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
            Rule::IntrinsicSignature => {
                "an intrinsic statement whose operand count or operand types are not its op's \
                 signature"
            }
            Rule::NextUnknown => "an `Iterator.next` result declared `unknown`",
            Rule::InitializerType => {
                "a global initializer whose return place is not the global's value type"
            }
            Rule::SysOp => "a `sys_op` terminator",
            Rule::TypeArguments => {
                "a direct call (not a `sys_op`) whose leading type arguments are not its \
                 callee's frame"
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

struct Checker<'a> {
    db: &'a dyn crate::Db,
    viewpoint: Viewpoint<'a>,
    /// The type parameters the subject's frame has a slot for.
    params: Vec<baml_type::ParamTy>,
    select: &'a dyn Fn(Rule) -> bool,
    violations: Vec<Violation>,
    unjudged: Vec<Violation>,
}

impl<'a> Checker<'a> {
    fn new(db: &'a dyn crate::Db, select: &'a dyn Fn(Rule) -> bool) -> Self {
        Self {
            db,
            viewpoint: Viewpoint::canonical(db),
            params: Vec::new(),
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
            Subject::Function(function) => {
                self.params = crate::dispatch::frame_params(
                    self.db,
                    super::enclosing_function(&function.identity),
                );
                self.function_declaration(function);
            }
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
                if self.wants(Rule::IntrinsicSignature) {
                    self.intrinsic_signature(body, site, *op, args);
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
                    match (
                        crate::dispatch::operand_ty(
                            self.db,
                            &|local| body.local(local).ty.clone(),
                            left,
                        ),
                        crate::dispatch::operand_ty(
                            self.db,
                            &|local| body.local(local).ty.clone(),
                            right,
                        ),
                    ) {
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
                match crate::dispatch::operand_ty(
                    self.db,
                    &|local| body.local(local).ty.clone(),
                    operand,
                ) {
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
                receiver,
                iface,
                method,
                ..
            } => self.dispatch_operand(
                body,
                site,
                "make_virtual_bound_method",
                iface,
                method,
                receiver,
            ),
            Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                method,
                ..
            } => {
                if self.wants(Rule::DispatchOperand) {
                    let decision = crate::dispatch::decide_type_keyed(
                        self.db,
                        &self.params,
                        self_ty,
                        iface,
                        method,
                    );
                    self.judge_dispatch(
                        site,
                        &decision,
                        &format!(
                            "make_virtual_function {method}: `Self` is `{}`",
                            self.render_template(self_ty),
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
                self.type_arguments(site, callee, *ntypeargs);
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
                self.never_call(body, site, callee, destination, *target);
            }
            Terminator::VirtualCall {
                iface,
                method,
                args,
                ntypeargs,
                self_arg,
                destination,
                target,
                ..
            } => {
                if self.wants(Rule::NeverCall) && self.method_returns_never(iface, method) {
                    let callee = format!("{}.{method}", self.render_template(&iface.to_template()));
                    self.never_destination(body, site, &callee, destination, *target);
                }
                match args.get(ntypeargs + self_arg) {
                    Some(operand) => {
                        self.dispatch_operand(body, site, "virtual_call", iface, method, operand);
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
                    && method.as_str() == "next"
                    && Some(iface.name.root())
                        == baml_compiler2_hir::package::lang_roots(self.db)
                            .get(baml_base::LangPackage::Baml)
                    && matches!(iface.name.namespace().as_slice(), [namespace] if namespace == "iter")
                    && iface.name.name().as_str() == "Iterator"
                    && let Place::Local(destination) = destination
                    && matches!(body.locals[destination.0].ty, RuntimeTy::Unknown)
                {
                    self.report(
                        Rule::NextUnknown,
                        site,
                        format!("{destination} is declared `unknown`"),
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
        iface: &TyTemplateInterface,
        method: &str,
        operand: &Operand<'_>,
    ) {
        if !self.wants(Rule::DispatchOperand) {
            return;
        }
        match crate::dispatch::decide_dispatch(self.db, &self.params, body, operand, iface, method)
        {
            Some((ty, decision)) => self.judge_dispatch(
                site,
                &decision,
                &format!(
                    "{what} {method}: dispatch operand {} is declared `{}`",
                    operand_text(operand),
                    self.render(&ty),
                ),
            ),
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

    /// A site when the dispatch decision does not leave it dispatched.
    fn judge_dispatch(
        &mut self,
        site: Site,
        decision: &crate::dispatch::Decision<'_>,
        dispatch: &str,
    ) {
        use crate::dispatch::Decision;
        let becomes = match decision {
            Decision::Stays => return,
            Decision::Direct(resolved) => format!(
                "which names {}",
                crate::function_display_name(self.db, resolved.func)
            ),
            Decision::Split(arms) => format!("a union split into {} arms", arms.len()),
        };
        self.report(
            Rule::DispatchOperand,
            site,
            format!("{dispatch}, {becomes}"),
        );
    }

    /// An intrinsic's operands against [`crate::IntrinsicOp::signature`]. An
    /// `<omitted>` operand is [`Rule::IntrinsicOmitted`]'s.
    fn intrinsic_signature(
        &mut self,
        body: &MirFunctionBody<'_>,
        site: Site,
        op: crate::IntrinsicOp,
        args: &[Operand<'_>],
    ) {
        let params = op.signature();
        if args.len() != params.len() {
            self.report(
                Rule::IntrinsicSignature,
                site,
                format!(
                    "intrinsic {op:?} takes {} operands, has {}",
                    params.len(),
                    args.len()
                ),
            );
            return;
        }
        for (param, operand) in params.iter().zip(args) {
            // Every value is an `unknown`, typed or not.
            if is_omitted(operand) || matches!(param.ty, RuntimeTy::Unknown) {
                continue;
            }
            match crate::dispatch::operand_ty(
                self.db,
                &|local| body.local(local).ty.clone(),
                operand,
            ) {
                Some(ty) if fits(&param.ty, &ty) => {}
                Some(ty) => self.report(
                    Rule::IntrinsicSignature,
                    site,
                    format!(
                        "intrinsic {op:?} takes `{}: {}`, {} is `{}`",
                        param.name,
                        self.render(&param.ty),
                        operand_text(operand),
                        self.render(&ty)
                    ),
                ),
                None => self.cannot_judge(
                    Rule::IntrinsicSignature,
                    site,
                    format!(
                        "intrinsic {op:?}: operand `{}` has no declared type",
                        param.name
                    ),
                ),
            }
        }
    }

    /// A direct call's leading type arguments against its callee's frame.
    /// Judged only for a `call` whose callee is a function constant. Not
    /// judged: a `sys_op`, which passes its type arguments last and is to
    /// leave MIR; a call through a local (its callee is a value, whose frame
    /// travels with it); the frame a `make_bound_method` writes out; and a
    /// function constant used as a value (`const fn`, `make_generic_function`).
    fn type_arguments(&mut self, site: Site, callee: &Operand<'_>, leading: usize) {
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
        let passed = leading + baked;
        if passed != frame {
            self.report(
                Rule::TypeArguments,
                site,
                format!(
                    "{} has a frame of {frame}, the call passes {passed} leading",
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
            ) => self.is_never(
                &baml_compiler2_hir_ty::callable::callable_signature(self.db, *function)
                    .return_type,
            ),
            _ => matches!(
                crate::dispatch::operand_ty(self.db, &|local| body.local(local).ty.clone(), callee),
                Some(RuntimeTy::Function { ret, .. }) if matches!(*ret, RuntimeTy::Never)
            ),
        };
        if returns_never {
            self.never_destination(body, site, &self.callee_name(callee), destination, target);
        }
    }

    /// Whether the method `method` of the interface `iface` is declared to
    /// return `never`.
    fn method_returns_never(&self, iface: &crate::TyTemplateInterface, method: &str) -> bool {
        use baml_compiler2_hir::loc::DeclRef;
        let Some(interface) = baml_compiler2_hir_ty::layout::interface_ref_of(self.db, &iface.name)
        else {
            return false;
        };
        let function = match interface {
            DeclRef::Source(interface) => {
                use baml_compiler2_hir::item_data::{function_data, interface_data};
                interface_data(self.db, interface)
                    .methods
                    .iter()
                    .copied()
                    .find(|&function| function_data(self.db, function).name.as_str() == method)
                    .map(DeclRef::Source)
            }
            DeclRef::External(_) => baml_compiler2_hir_ty::extern_loc::extern_interface_method(
                self.db,
                &iface.name,
                &baml_base::Name::new(method),
            )
            .map(DeclRef::External),
        };
        function.is_some_and(|function| {
            self.is_never(
                &baml_compiler2_hir_ty::callable::callable_signature(self.db, function).return_type,
            )
        })
    }

    /// Whether a declared type is `never` once its aliases are expanded, as
    /// lowering expands them. A function value's type in MIR is already a
    /// run-time type, aliases expanded.
    fn is_never(&self, ty: &baml_type::Ty) -> bool {
        match ty {
            baml_type::Ty::Never => true,
            baml_type::Ty::TypeAlias(head) => matches!(
                crate::RuntimeLowering::of(self.db, head.root()).convert(ty),
                RuntimeTy::Never
            ),
            _ => false,
        }
    }

    /// A call to `callee`, which returns `never`, writes a local declared
    /// `never` and continues to an `unreachable` block.
    fn never_destination(
        &mut self,
        body: &MirFunctionBody<'_>,
        site: Site,
        callee: &str,
        destination: &Place,
        target: BlockId,
    ) {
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
                    "{callee} returns `never`; writes {destination}: `{destination_ty}`{}",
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
}

/// Whether every value of `ty` is a value of `param`, for the types
/// [`crate::IntrinsicOp::signature`] states: `unknown`, unions, and a primitive
/// holding its literals. `never` has no values, so it fits anything.
fn fits(param: &RuntimeTy, ty: &RuntimeTy) -> bool {
    match (param, ty) {
        (RuntimeTy::Unknown, _) | (_, RuntimeTy::Never) => true,
        (_, RuntimeTy::Union(members)) => members.iter().all(|member| fits(param, member)),
        (RuntimeTy::Union(members), _) => members.iter().any(|member| fits(member, ty)),
        (RuntimeTy::String, RuntimeTy::Literal(Literal::String(_), _)) => true,
        _ => param == ty,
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
            | Rvalue::LoadType(_)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BasicBlock, LocalDecl, Statement};

    /// A database for bodies that name no package: the rules these tests
    /// judge read none. Shared with `intrinsic_tests`.
    #[salsa::db]
    #[derive(Clone, Default)]
    pub(super) struct TestDb {
        storage: salsa::Storage<Self>,
    }

    #[salsa::db]
    impl salsa::Database for TestDb {}

    #[salsa::db]
    impl baml_compiler2_hir::Db for TestDb {
        fn source_roots(&self) -> baml_base::SourceRootTable {
            unreachable!("these bodies name no package")
        }
    }

    #[salsa::db]
    impl crate::Db for TestDb {}

    fn local(ty: RuntimeTy) -> LocalDecl {
        LocalDecl {
            name: None,
            ty,
            span: None,
            scope_span: None,
            is_captured: false,
        }
    }

    fn block(
        id: usize,
        statements: Vec<Statement<'static>>,
        terminator: Terminator<'static>,
    ) -> BasicBlock<'static> {
        let mut block = BasicBlock::new(BlockId(id));
        block.statements = statements;
        block.terminator = Some(terminator);
        block
    }

    /// `() -> never`, the type of the callee local `_1`.
    fn never_function() -> RuntimeTy {
        RuntimeTy::Function {
            params: Box::new([]),
            ret: Box::new(RuntimeTy::Never),
            throws: Box::new(RuntimeTy::Never),
        }
    }

    /// `_1 = make_closure lambda[0]()` and `_destination = call copy _1() ->
    /// [bb1]`, then `bb1` ends in `then`.
    fn calls_never(destination: usize, then: Terminator<'static>) -> Vec<BasicBlock<'static>> {
        vec![
            block(
                0,
                vec![Statement {
                    kind: StatementKind::Assign {
                        destination: Place::Local(Local(1)),
                        value: Rvalue::MakeClosure {
                            lambda_idx: 0,
                            captures: Vec::new(),
                            type_arg_templates: Vec::new(),
                        },
                    },
                    span: None,
                }],
                Terminator::Call {
                    has_trace: false,
                    argument_layout: None,
                    callee: Operand::copy_local(Local(1)),
                    args: Vec::new(),
                    ntypeargs: 0,
                    destination: Place::Local(Local(destination)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            block(1, Vec::new(), then),
        ]
    }

    /// The sites of `rule` in `body`, and whether the verifier rejects it
    /// for breaking `rule`.
    fn judge(body: &MirFunctionBody<'_>, rule: Rule) -> (usize, bool) {
        let db = TestDb::default();
        let subject = Subject::Initializer {
            body,
            binding: None,
        };
        let sites = count_violations(&db, subject)
            .violations
            .iter()
            .filter(|violation| violation.rule == rule)
            .count();
        let rejected =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::verify(&db, subject)))
                .err()
                .is_some_and(|panic| {
                    let message = panic.downcast_ref::<String>().map_or("", String::as_str);
                    message.starts_with(rule.statement())
                });
        (sites, rejected)
    }

    #[test]
    fn a_never_call_that_writes_another_type_and_returns_is_rejected() {
        // `_0: int = call copy _1()` where `_1: () -> never`, continuing to
        // `return`: the shape lowering gave `exit()` as the value of an
        // `int` function.
        let wrong = MirFunctionBody {
            blocks: calls_never(0, Terminator::Return),
            entry: BlockId(0),
            locals: vec![local(RuntimeTy::Int), local(never_function())],
        };
        assert_eq!(judge(&wrong, Rule::NeverCall), (1, true));

        let right = MirFunctionBody {
            blocks: calls_never(2, Terminator::Unreachable),
            entry: BlockId(0),
            locals: vec![
                local(RuntimeTy::Int),
                local(never_function()),
                local(RuntimeTy::Never),
            ],
        };
        assert_eq!(judge(&right, Rule::NeverCall), (0, false));
        let db = TestDb::default();
        let subject = Subject::Initializer {
            body: &right,
            binding: None,
        };
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::verify(&db, subject)))
                .is_ok()
        );
    }

    #[test]
    fn a_read_of_a_never_local_is_rejected() {
        // The call is right, but its `never` result is then copied out.
        let mut blocks = calls_never(2, Terminator::Unreachable);
        blocks[1] = block(
            1,
            vec![Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(Operand::copy_local(Local(2))),
                },
                span: None,
            }],
            Terminator::Unreachable,
        );
        let body = MirFunctionBody {
            blocks,
            entry: BlockId(0),
            locals: vec![
                local(RuntimeTy::Int),
                local(never_function()),
                local(RuntimeTy::Never),
            ],
        };
        assert_eq!(judge(&body, Rule::NeverRead), (1, true));
    }
}

#[cfg(test)]
mod intrinsic_tests {
    use std::{path::PathBuf, sync::Arc};

    use baml_base::{FileId, SourceFile, SourceRoot, SourceRootKind};

    use super::{tests::TestDb, *};
    use crate::{BasicBlock, InlineScope, IntrinsicOp, LocalDecl, LogLevel, Statement};

    /// A body whose one block holds `statement` and returns.
    fn body_with(statement: StatementKind<'static>) -> MirFunctionBody<'static> {
        let mut block = BasicBlock::new(BlockId(0));
        block.statements = vec![Statement {
            kind: statement,
            span: None,
        }];
        block.terminator = Some(Terminator::Return);
        MirFunctionBody {
            blocks: vec![block],
            entry: BlockId(0),
            locals: vec![LocalDecl {
                name: None,
                ty: RuntimeTy::Null,
                span: None,
                scope_span: None,
                is_captured: false,
            }],
        }
    }

    fn log(args: Vec<Operand<'static>>) -> StatementKind<'static> {
        StatementKind::Intrinsic {
            op: IntrinsicOp::Log(LogLevel::Info),
            args,
        }
    }

    fn text(value: &str) -> Operand<'static> {
        Operand::Constant(Constant::String(value.into()))
    }

    /// The sites `rule` finds in `body`, and whether the verifier rejects it.
    fn judge(db: &TestDb, body: &MirFunctionBody<'_>, rule: Rule) -> (usize, bool) {
        let subject = Subject::Initializer {
            body,
            binding: None,
        };
        let sites = count_violations(db, subject)
            .violations
            .iter()
            .filter(|violation| violation.rule == rule)
            .count();
        let rejected = std::panic::catch_unwind(|| assert_rules(db, subject)).is_err_and(|panic| {
            panic
                .downcast_ref::<String>()
                .is_some_and(|message| message.starts_with(rule.statement()))
        });
        (sites, rejected)
    }

    #[test]
    fn an_omitted_intrinsic_operand_is_rejected() {
        let db = TestDb::default();
        let omitted = body_with(log(vec![
            text("x"),
            Operand::Constant(Constant::OmittedArg),
        ]));
        assert_eq!(judge(&db, &omitted, Rule::IntrinsicOmitted), (1, true));
        let null = body_with(log(vec![text("x"), Operand::Constant(Constant::Null)]));
        assert_eq!(judge(&db, &null, Rule::IntrinsicOmitted), (0, false));
    }

    #[test]
    fn an_intrinsic_off_its_signature_is_rejected() {
        let db = TestDb::default();
        let short = body_with(log(vec![text("x")]));
        assert_eq!(judge(&db, &short, Rule::IntrinsicSignature), (1, true));
        let int_name = body_with(log(vec![text("x"), Operand::Constant(Constant::Int(1))]));
        assert_eq!(judge(&db, &int_name, Rule::IntrinsicSignature), (1, true));
        let named = body_with(log(vec![text("x"), text("event")]));
        assert_eq!(judge(&db, &named, Rule::IntrinsicSignature), (0, false));
    }

    #[test]
    fn an_intrinsic_in_an_inlined_block_is_rejected() {
        let db = TestDb::default();
        let root = SourceRoot::new(
            &db,
            PathBuf::from("."),
            SourceRootKind::Workspace,
            None,
            Vec::new(),
            None,
            Vec::new(),
        );
        let file = SourceFile::new(
            &db,
            String::new(),
            PathBuf::from("f.baml"),
            FileId::new(0),
            root,
        );
        let callee = MirFunctionId::Declared(baml_compiler2_hir::loc::FunctionLoc::new(
            &db,
            file,
            baml_compiler2_hir::ids::LocalItemId::new(0, 0),
        ));
        let mut body = body_with(log(vec![text("x"), Operand::Constant(Constant::Null)]));
        assert_eq!(judge(&db, &body, Rule::InlinedIntrinsic), (0, false));
        body.blocks[0].inline = Some(Arc::new(InlineScope {
            callee,
            call_span: None,
            parent: None,
            native: false,
        }));
        assert_eq!(judge(&db, &body, Rule::InlinedIntrinsic), (1, true));
    }
}
