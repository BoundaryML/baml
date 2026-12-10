//! Recursive-descent MIR text parser whose accepted syntax matches
//! [`crate::pretty`] 1-to-1.
//!
//! Used for:
//! 1. `//baml:trust_me_bro` inline MIR function bodies ([`parse_mir_body_text`]).
//! 2. Round-trip parsing of `pretty.rs` (`baml mir` stdout) output
//!    ([`parse_pretty_function`]).

use baml_base::Name;
use baml_bcu::mir::{
    AggregateKind, BasicBlock, BinOp, BlockId, BuiltinTraceHook, CallHeapOp, CellId, Constant,
    IndexKind, InlineHeapOp, IntrinsicOp, Landing, Local, LocalDecl, LogLevel, MirFunctionBody,
    Operand, OperandKind, Place, RuntimeTy, Rvalue, Statement, StatementKind, SwitchKey,
    Terminator, TyTemplate, TypeTest, UnaryOp,
};
use baml_type::Literal;

/// Parse an inline MIR body for a `//baml:trust_me_bro` function.
///
/// Pre-seeds `_0` and `_1..=_arity` from `locals` (derived from the function's
/// declared signature). Additional locals may be declared explicitly with
/// `let _N: <ty>;` or referenced directly (auto-creating `RuntimeTy::Unknown`
/// temp slots). Generic type parameters named in `type_param_names` resolve
/// inside `load_type(...)` to `TyTemplate::TypeArgRef(idx)`.
pub fn parse_mir_body_text(
    src: &str,
    locals: Vec<LocalDecl>,
    type_param_names: &[String],
) -> Result<MirFunctionBody, String> {
    let mut parser = MirParser::new(src, locals, type_param_names);
    let body = parser.parse_body_until_eof()?;
    Ok(body)
}

/// Bidirectionally validate that a parsed `//baml:trust_me_bro` body matches its
/// declared [`baml_compiler2_ast::TrustMeBroKind`]:
/// - `Sync` (`//baml:trust_me_bro`): must NOT contain any suspending operation
///   (`CallHeapOp::Suspend`, `Terminator::Await`, or `Terminator::Spawn`).
/// - `Suspend` (`//baml:trust_me_bro(suspend)`): MUST contain at least one
///   suspending operation.
pub fn validate_trust_me_bro_kind(
    body: &MirFunctionBody,
    kind: baml_compiler2_ast::TrustMeBroKind,
) -> Result<(), String> {
    let first_suspend = body.blocks.iter().find_map(|bb| match &bb.terminator {
        Some(Terminator::HeapCall {
            op: CallHeapOp::Suspend(sub),
            ..
        }) => Some(sub.name()),
        Some(Terminator::Await { .. }) => Some("await"),
        Some(Terminator::Spawn { .. }) => Some("spawn"),
        _ => None,
    });
    match (kind, first_suspend) {
        (baml_compiler2_ast::TrustMeBroKind::Sync, Some(op_name)) => Err(format!(
            "suspending operation `{op_name}` requires `//baml:trust_me_bro(suspend)`"
        )),
        (baml_compiler2_ast::TrustMeBroKind::Suspend, None) => Err(
            "`//baml:trust_me_bro(suspend)` declared, but body contains no suspending operation; use `//baml:trust_me_bro`"
                .to_string(),
        ),
        _ => Ok(()),
    }
}

/// Parse a full `pretty.rs` function dump (`fn name(...) -> RetTy { ... }`)
/// into a [`MirFunctionBody`].
pub fn parse_pretty_function(src: &str) -> Result<MirFunctionBody, String> {
    let mut parser = MirParser::new(src, Vec::new(), &[]);
    parser.skip_ws_and_comments();
    parser.expect_keyword("fn")?;
    // Skip function display name up to `(`.
    parser.skip_ws_and_comments();
    let name_start = parser.pos;
    while !parser.at_eof() && parser.peek_byte() != Some(b'(') {
        parser.pos += 1;
    }
    if parser.pos == name_start {
        return Err(parser.err("expected function name after `fn`"));
    }
    parser.expect_char('(')?;
    // Skip parameter list (handling nested parens/angle brackets).
    let mut paren_depth = 1usize;
    while !parser.at_eof() && paren_depth > 0 {
        match parser.peek_byte() {
            Some(b'(') => paren_depth += 1,
            Some(b')') => paren_depth -= 1,
            Some(b'"') => {
                let _ = parser.parse_quoted_string()?;
                continue;
            }
            _ => {}
        }
        parser.pos += 1;
    }
    if paren_depth != 0 {
        return Err(parser.err("unclosed parameter list in `fn` header"));
    }
    parser.skip_ws_and_comments();
    // Optional `-> RetTy` before `{`.
    if parser.eat_str("->") {
        while !parser.at_eof() && parser.peek_byte() != Some(b'{') {
            if parser.peek_byte() == Some(b'"') {
                let _ = parser.parse_quoted_string()?;
            } else {
                parser.pos += 1;
            }
        }
    }
    parser.expect_char('{')?;
    let body = parser.parse_body_until_rbrace()?;
    parser.expect_char('}')?;
    parser.skip_ws_and_comments();
    Ok(body)
}

struct MirParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    locals: Vec<LocalDecl>,
    type_param_names: &'a [String],
}

impl<'a> MirParser<'a> {
    fn new(src: &'a str, locals: Vec<LocalDecl>, type_param_names: &'a [String]) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            locals,
            type_param_names,
        }
    }

    fn at_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek_byte(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn line_col(&self) -> (usize, usize) {
        let mut line = 1;
        let mut col = 1;
        for &b in &self.bytes[..self.pos.min(self.bytes.len())] {
            if b == b'\n' {
                line += 1;
                col = 1;
            } else {
                col += 1;
            }
        }
        (line, col)
    }

    fn err(&self, msg: impl std::fmt::Display) -> String {
        let (line, col) = self.line_col();
        format!("MIR parse error at {line}:{col}: {msg}")
    }

    fn skip_inline_spaces(&mut self) {
        while let Some(b) = self.peek_byte() {
            if b == b' ' || b == b'\t' || b == b'\r' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            while let Some(b) = self.peek_byte() {
                if b.is_ascii_whitespace() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if self.rest().starts_with("//") {
                while let Some(b) = self.peek_byte() {
                    self.pos += 1;
                    if b == b'\n' {
                        break;
                    }
                }
            } else {
                break;
            }
        }
    }

    fn eat_char(&mut self, ch: char) -> bool {
        self.skip_ws_and_comments();
        if self.rest().starts_with(ch) {
            self.pos += ch.len_utf8();
            true
        } else {
            false
        }
    }

    fn expect_char(&mut self, ch: char) -> Result<(), String> {
        if self.eat_char(ch) {
            Ok(())
        } else {
            Err(self.err(format!("expected `{ch}`")))
        }
    }

    fn eat_str(&mut self, s: &str) -> bool {
        self.skip_ws_and_comments();
        if self.rest().starts_with(s) {
            self.pos += s.len();
            true
        } else {
            false
        }
    }

    fn expect_str(&mut self, s: &str) -> Result<(), String> {
        if self.eat_str(s) {
            Ok(())
        } else {
            Err(self.err(format!("expected `{s}`")))
        }
    }

    fn is_ident_continue(b: u8) -> bool {
        b.is_ascii_alphanumeric() || b == b'_'
    }

    fn peek_keyword(&mut self, kw: &str) -> bool {
        self.skip_ws_and_comments();
        let rest = self.rest();
        if let Some(after) = rest.strip_prefix(kw) {
            after
                .as_bytes()
                .first()
                .is_none_or(|&b| !Self::is_ident_continue(b))
        } else {
            false
        }
    }

    fn eat_keyword(&mut self, kw: &str) -> bool {
        if self.peek_keyword(kw) {
            self.pos += kw.len();
            true
        } else {
            false
        }
    }

    fn expect_keyword(&mut self, kw: &str) -> Result<(), String> {
        if self.eat_keyword(kw) {
            Ok(())
        } else {
            Err(self.err(format!("expected keyword `{kw}`")))
        }
    }

    fn parse_ident(&mut self) -> Result<&'a str, String> {
        self.skip_ws_and_comments();
        let start = self.pos;
        if let Some(b) = self.peek_byte()
            && (b.is_ascii_alphabetic() || b == b'_')
        {
            self.pos += 1;
            while let Some(b) = self.peek_byte() {
                if Self::is_ident_continue(b) {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            Ok(&self.src[start..self.pos])
        } else {
            Err(self.err("expected identifier"))
        }
    }

    fn parse_usize(&mut self) -> Result<usize, String> {
        self.skip_ws_and_comments();
        let start = self.pos;
        while let Some(b) = self.peek_byte() {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(self.err("expected unsigned integer"));
        }
        self.src[start..self.pos]
            .parse::<usize>()
            .map_err(|e| self.err(format!("invalid integer: {e}")))
    }

    fn parse_u32(&mut self) -> Result<u32, String> {
        self.skip_ws_and_comments();
        let start = self.pos;
        while let Some(b) = self.peek_byte() {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(self.err("expected u32 integer"));
        }
        self.src[start..self.pos]
            .parse::<u32>()
            .map_err(|e| self.err(format!("invalid u32: {e}")))
    }

    fn parse_i64(&mut self) -> Result<i64, String> {
        self.skip_ws_and_comments();
        let start = self.pos;
        if self.peek_byte() == Some(b'-') {
            self.pos += 1;
        }
        let digit_start = self.pos;
        while let Some(b) = self.peek_byte() {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == digit_start {
            return Err(self.err("expected signed integer"));
        }
        self.src[start..self.pos]
            .parse::<i64>()
            .map_err(|e| self.err(format!("invalid i64: {e}")))
    }

    fn parse_local(&mut self) -> Result<Local, String> {
        self.skip_ws_and_comments();
        if self.peek_byte() != Some(b'_') {
            return Err(self.err("expected local `_N`"));
        }
        self.pos += 1;
        let start = self.pos;
        while let Some(b) = self.peek_byte() {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(self.err("expected local index after `_`"));
        }
        let idx = self.src[start..self.pos]
            .parse::<usize>()
            .map_err(|e| self.err(format!("invalid local index: {e}")))?;
        self.ensure_local(idx);
        Ok(Local(idx))
    }

    fn ensure_local(&mut self, idx: usize) {
        while self.locals.len() <= idx {
            self.locals.push(LocalDecl {
                name: None,
                ty: RuntimeTy::Unknown,
                span: None,
                scope_span: None,
                is_captured: false,
                maybe_omitted: false,
                checked_unknown: false,
            });
        }
    }

    fn parse_block_id(&mut self) -> Result<BlockId, String> {
        self.skip_ws_and_comments();
        if !self.rest().starts_with("bb") {
            return Err(self.err("expected block id `bbN`"));
        }
        self.pos += 2;
        let start = self.pos;
        while let Some(b) = self.peek_byte() {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(self.err("expected block number after `bb`"));
        }
        let idx = self.src[start..self.pos]
            .parse::<usize>()
            .map_err(|e| self.err(format!("invalid block id: {e}")))?;
        Ok(BlockId(idx))
    }

    fn parse_body_until_eof(&mut self) -> Result<MirFunctionBody, String> {
        let blocks = self.parse_locals_and_blocks(false)?;
        self.finish_body(blocks)
    }

    fn parse_body_until_rbrace(&mut self) -> Result<MirFunctionBody, String> {
        let blocks = self.parse_locals_and_blocks(true)?;
        self.finish_body(blocks)
    }

    fn finish_body(&mut self, parsed_blocks: Vec<BasicBlock>) -> Result<MirFunctionBody, String> {
        if parsed_blocks.is_empty() {
            return Err(self.err("MIR body must contain at least one basic block (`bb0: { ... }`)"));
        }
        let max_id = parsed_blocks.iter().map(|b| b.id.0).max().unwrap_or(0);
        let mut ordered: Vec<Option<BasicBlock>> = vec![None; max_id + 1];
        for block in parsed_blocks {
            let idx = block.id.0;
            if ordered[idx].is_some() {
                return Err(format!("duplicate basic block `bb{idx}`"));
            }
            ordered[idx] = Some(block);
        }
        let mut blocks = Vec::with_capacity(ordered.len());
        for (idx, maybe_bb) in ordered.into_iter().enumerate() {
            match maybe_bb {
                Some(bb) => blocks.push(bb),
                None => {
                    return Err(format!(
                        "basic blocks must be densely numbered starting at `bb0`; missing `bb{idx}`"
                    ));
                }
            }
        }
        // Ensure at least `_0` exists if no locals were pre-seeded or referenced.
        if self.locals.is_empty() {
            self.ensure_local(0);
        }
        Ok(MirFunctionBody {
            blocks,
            entry: BlockId(0),
            locals: std::mem::take(&mut self.locals),
            captures: Vec::new(),
        })
    }

    fn parse_locals_and_blocks(&mut self, stop_at_rbrace: bool) -> Result<Vec<BasicBlock>, String> {
        // 1. Optional `let _N: <Ty> ...` declarations.
        loop {
            self.skip_ws_and_comments();
            if self.at_eof() || (stop_at_rbrace && self.peek_byte() == Some(b'}')) {
                break;
            }
            if self.eat_keyword("let") {
                self.parse_local_decl_line()?;
            } else {
                break;
            }
        }

        // 2. Basic blocks `bbN ...: { ... }`.
        let mut blocks = Vec::new();
        loop {
            self.skip_ws_and_comments();
            if self.at_eof() || (stop_at_rbrace && self.peek_byte() == Some(b'}')) {
                break;
            }
            blocks.push(self.parse_basic_block()?);
        }
        Ok(blocks)
    }

    fn parse_local_decl_line(&mut self) -> Result<(), String> {
        let local = self.parse_local()?;
        self.expect_char(':')?;
        let ty = self.parse_runtime_ty()?;

        // Check optional `[maybe omitted]`, `[captured]`, `;`, and trailing `// ...` metadata
        // on the same line (preserving pretty.rs round-trip metadata).
        let mut maybe_omitted = false;
        let mut is_captured = false;
        let mut checked_unknown = false;
        let mut name: Option<Name> = None;

        loop {
            self.skip_inline_spaces();
            if self.rest().starts_with("[maybe omitted]") {
                self.pos += "[maybe omitted]".len();
                maybe_omitted = true;
            } else if self.rest().starts_with("[captured]") {
                self.pos += "[captured]".len();
                is_captured = true;
            } else if self.peek_byte() == Some(b';') {
                self.pos += 1;
            } else {
                break;
            }
        }

        self.skip_inline_spaces();
        if self.rest().starts_with("//") {
            let comment_start = self.pos;
            while let Some(b) = self.peek_byte() {
                if b == b'\n' {
                    break;
                }
                self.pos += 1;
            }
            let comment_line = &self.src[comment_start..self.pos];
            // Parse pretty.rs annotations in `// <name> // return // param // checked unknown [captured]`.
            let comment_line =
                if let Some(stripped) = comment_line.trim_end().strip_suffix("[captured]") {
                    is_captured = true;
                    stripped
                } else {
                    comment_line
                };
            for part in comment_line.split("//") {
                let part = part.trim();
                if part.is_empty() || part == "return" || part == "param" {
                    continue;
                }
                if part == "checked unknown" {
                    checked_unknown = true;
                } else if name.is_none() {
                    name = Some(Name::new(part));
                }
            }
        }

        self.ensure_local(local.0);
        let decl = &mut self.locals[local.0];
        decl.ty = ty;
        if name.is_some() {
            decl.name = name;
        }
        decl.maybe_omitted |= maybe_omitted;
        decl.is_captured |= is_captured;
        decl.checked_unknown |= checked_unknown;
        Ok(())
    }

    fn parse_basic_block(&mut self) -> Result<BasicBlock, String> {
        let id = self.parse_block_id()?;
        let mut bb = BasicBlock::new(id);

        // Parse optional bracketed block metadata in any order:
        // `[landing _E, _C]`, `[unwind bbU]`, `[handling bbH]`, `[shielded]`, `[inlined ...]`
        loop {
            self.skip_ws_and_comments();
            if self.peek_byte() != Some(b'[') {
                break;
            }
            self.pos += 1;
            self.skip_ws_and_comments();
            if self.eat_keyword("landing") {
                let error_local = self.parse_local()?;
                self.expect_char(',')?;
                let context_local = self.parse_local()?;
                self.expect_char(']')?;
                bb.landing = Some(Landing {
                    error_local,
                    context_local,
                });
            } else if self.eat_keyword("unwind") {
                let target = self.parse_block_id()?;
                self.expect_char(']')?;
                bb.unwind = Some(target);
            } else if self.eat_keyword("handling") {
                let target = self.parse_block_id()?;
                self.expect_char(']')?;
                bb.handling = Some(target);
            } else if self.eat_keyword("shielded") {
                self.expect_char(']')?;
                bb.shielded = true;
            } else if self.eat_keyword("inlined") {
                // Consume until matching `]`.
                while !self.at_eof() && self.peek_byte() != Some(b']') {
                    self.pos += 1;
                }
                self.expect_char(']')?;
            } else {
                return Err(self.err("unknown basic block attribute"));
            }
        }

        self.expect_char(':')?;
        self.expect_char('{')?;

        loop {
            self.skip_ws_and_comments();
            if self.eat_char('}') {
                break;
            }
            if self.at_eof() {
                return Err(self.err("unclosed basic block `{`"));
            }
            if bb.terminator.is_some() {
                return Err(self.err("unexpected token after block terminator"));
            }

            if self.eat_keyword("goto") {
                self.expect_str("->")?;
                let target = self.parse_block_id()?;
                self.expect_char(';')?;
                bb.terminator = Some(Terminator::Goto { target });
            } else if self.eat_keyword("branch") {
                let condition = self.parse_operand()?;
                self.expect_str("->")?;
                self.expect_char('[')?;
                let then_block = self.parse_block_id()?;
                self.expect_char(',')?;
                let else_block = self.parse_block_id()?;
                self.expect_char(']')?;
                self.expect_char(';')?;
                bb.terminator = Some(Terminator::Branch {
                    condition,
                    then_block,
                    else_block,
                });
            } else if self.eat_keyword("switch") {
                let term = self.parse_switch_terminator()?;
                bb.terminator = Some(term);
            } else if self.eat_keyword("return") {
                self.expect_char(';')?;
                bb.terminator = Some(Terminator::Return);
            } else if self.eat_keyword("unreachable") {
                self.expect_char(';')?;
                bb.terminator = Some(Terminator::Unreachable);
            } else if self.eat_keyword("throw") {
                let value = self.parse_operand()?;
                self.expect_char(';')?;
                bb.terminator = Some(Terminator::Throw { value });
            } else if self.eat_keyword("rethrow") {
                let value = self.parse_operand()?;
                self.expect_keyword("with")?;
                let context = self.parse_operand()?;
                self.expect_char(';')?;
                bb.terminator = Some(Terminator::Rethrow { value, context });
            } else if self.eat_keyword("nop") {
                self.expect_char(';')?;
                bb.statements.push(Statement {
                    kind: StatementKind::Nop,
                    span: None,
                });
            } else if self.eat_keyword("drop") {
                self.expect_char('(')?;
                let place = self.parse_place()?;
                self.expect_char(')')?;
                self.expect_char(';')?;
                bb.statements.push(Statement {
                    kind: StatementKind::Drop(place),
                    span: None,
                });
            } else if self.eat_keyword("fresh_cell") {
                self.expect_char('(')?;
                let local = self.parse_local()?;
                let carry_value = if self.eat_char(',') {
                    self.expect_keyword("carry")?;
                    true
                } else {
                    false
                };
                self.expect_char(')')?;
                self.expect_char(';')?;
                bb.statements.push(Statement {
                    kind: StatementKind::FreshCell { local, carry_value },
                    span: None,
                });
            } else if self.eat_keyword("bind_type") {
                self.expect_char('(')?;
                let slot = self.parse_u32()?;
                self.expect_keyword("as")?;
                let param = baml_type::SCOPED_PARAM_BIT | self.parse_u32()?;
                let mut args = Vec::new();
                while self.eat_char(',') {
                    args.push(self.parse_operand()?);
                }
                self.expect_char(')')?;
                self.expect_char(';')?;
                bb.statements.push(Statement {
                    kind: StatementKind::Intrinsic {
                        op: IntrinsicOp::BindType { slot, param },
                        args,
                    },
                    span: None,
                });
            } else if self.eat_keyword("builtin_trace_hook") {
                self.expect_char('(')?;
                let ident = self.parse_ident()?;
                let mode = match ident {
                    "Hidden" | "hidden" => BuiltinTraceHook::Hidden,
                    "Timing" | "timing" => BuiltinTraceHook::Timing,
                    "Span" | "span" => BuiltinTraceHook::Span,
                    "Rich" | "rich" => BuiltinTraceHook::Rich,
                    "EmptySpan" | "empty_span" => BuiltinTraceHook::EmptySpan,
                    other => return Err(self.err(format!("unknown builtin trace hook `{other}`"))),
                };
                self.expect_char(')')?;
                self.expect_char(';')?;
                bb.statements.push(Statement {
                    kind: StatementKind::Intrinsic {
                        op: IntrinsicOp::BuiltinTraceHook(mode),
                        args: Vec::new(),
                    },
                    span: None,
                });
            } else if self.eat_keyword("intrinsic") {
                let op_name = self.parse_ident()?;
                let op = match op_name {
                    "apply_trace_hook" => IntrinsicOp::ApplyTraceHook,
                    "log_info" => IntrinsicOp::Log(LogLevel::Info),
                    "log_debug" => IntrinsicOp::Log(LogLevel::Debug),
                    "log_warn" => IntrinsicOp::Log(LogLevel::Warn),
                    "log_error" => IntrinsicOp::Log(LogLevel::Error),
                    other => return Err(self.err(format!("unknown intrinsic `{other}`"))),
                };
                let args = self.parse_paren_operands()?;
                self.expect_char(';')?;
                bb.statements.push(Statement {
                    kind: StatementKind::Intrinsic { op, args },
                    span: None,
                });
            } else {
                // Starts with `<place> = ...`: either a terminator (`do_not_use_heap_call`, `call`,
                // `call_value`, `spawn`, `await`, `narrow_bind`) or an `Assign` statement.
                let destination = self.parse_place()?;
                self.expect_char('=')?;
                if self.eat_keyword("do_not_use_heap_call") {
                    let term = self.parse_heap_call_terminator(destination)?;
                    bb.terminator = Some(term);
                } else if self.eat_keyword("call") {
                    let term = self.parse_call_terminator(destination)?;
                    bb.terminator = Some(term);
                } else if self.eat_keyword("call_value") {
                    let term = self.parse_call_value_terminator(destination)?;
                    bb.terminator = Some(term);
                } else if self.eat_keyword("spawn") {
                    let plan = self.parse_operand()?;
                    self.expect_str("->")?;
                    let resume = self.parse_block_id()?;
                    self.expect_char(';')?;
                    bb.terminator = Some(Terminator::Spawn {
                        plan,
                        future: destination,
                        resume,
                    });
                } else if self.eat_keyword("await") {
                    let future = self.parse_place()?;
                    let (target, unwind) = self.parse_call_targets()?;
                    self.expect_char(';')?;
                    bb.terminator = Some(Terminator::Await {
                        future,
                        destination,
                        target,
                        unwind,
                    });
                } else if self.eat_keyword("narrow_bind") {
                    let Place::Local(dest_local) = destination else {
                        return Err(self.err("narrow_bind destination must be a local `_N`"));
                    };
                    let source = self.parse_operand()?;
                    self.expect_keyword("as")?;
                    let template = self.parse_ty_template()?;
                    self.expect_str("->")?;
                    self.expect_char('[')?;
                    let then_block = self.parse_block_id()?;
                    self.expect_char(',')?;
                    let else_block = self.parse_block_id()?;
                    self.expect_char(']')?;
                    self.expect_char(';')?;
                    bb.terminator = Some(Terminator::NarrowBind {
                        source,
                        test: TypeTest::Template(template),
                        destination: dest_local,
                        then_block,
                        else_block,
                    });
                } else {
                    let value = self.parse_rvalue()?;
                    self.expect_char(';')?;
                    bb.statements.push(Statement {
                        kind: StatementKind::Assign { destination, value },
                        span: None,
                    });
                }
            }
        }

        Ok(bb)
    }

    fn parse_switch_terminator(&mut self) -> Result<Terminator, String> {
        let discriminant = self.parse_operand()?;
        self.expect_char('[')?;
        let mut arms = Vec::new();
        let mut otherwise = None;

        loop {
            self.skip_ws_and_comments();
            if self.eat_char(']') {
                break;
            }
            // Handle leading comma emitted by pretty.rs when `arms` is empty (`[, otherwise: bb0]`).
            if self.eat_char(',') {
                continue;
            }
            if self.eat_keyword("otherwise") {
                self.expect_char(':')?;
                otherwise = Some(self.parse_block_id()?);
                let _ = self.eat_char(',');
                self.expect_char(']')?;
                break;
            }
            let val = self.parse_i64()?;
            self.expect_char(':')?;
            let target = self.parse_block_id()?;
            arms.push((SwitchKey::Int(val), target));
            let _ = self.eat_char(',');
        }

        let otherwise =
            otherwise.ok_or_else(|| self.err("switch terminator missing `otherwise: bbN`"))?;
        let exhaustive = if self.eat_char('(') {
            self.expect_keyword("exhaustive")?;
            self.expect_char(')')?;
            true
        } else {
            false
        };
        self.expect_char(';')?;
        Ok(Terminator::Switch {
            discriminant,
            arms,
            otherwise,
            exhaustive,
            arm_names: Vec::new(),
        })
    }

    fn parse_call_targets(&mut self) -> Result<(BlockId, Option<BlockId>), String> {
        self.expect_str("->")?;
        self.expect_char('[')?;
        let target = self.parse_block_id()?;
        let unwind = if self.eat_char(',') {
            self.expect_keyword("unwind")?;
            self.expect_char(':')?;
            Some(self.parse_block_id()?)
        } else {
            None
        };
        self.expect_char(']')?;
        Ok((target, unwind))
    }

    fn parse_heap_call_terminator(&mut self, destination: Place) -> Result<Terminator, String> {
        let op_name = self.parse_ident()?;
        let op = match CallHeapOp::from_name(op_name) {
            Some(op) => op,
            None if InlineHeapOp::from_name(op_name).is_some() => {
                return Err(self.err(format!(
                    "infallible heap operation `{op_name}` cannot use `do_not_use_heap_call`; use `heap.{op_name}(...)`"
                )));
            }
            None => return Err(self.err(format!("unknown heap operation `{op_name}`"))),
        };
        let type_args = if self.eat_char('<') {
            self.parse_operand_list_until('>')?
        } else {
            Vec::new()
        };
        let args = self.parse_paren_operands()?;
        if type_args.len() != op.type_arity() {
            let params = op.type_params();
            let expected = if params.is_empty() {
                String::new()
            } else {
                format!(" (<{}>)", params.join(", "))
            };
            return Err(self.err(format!(
                "`do_not_use_heap_call {op_name}` expects {} type argument(s){expected}, got {}",
                op.type_arity(),
                type_args.len(),
            )));
        }
        if args.len() != op.value_arity() {
            return Err(self.err(format!(
                "`do_not_use_heap_call {op_name}` expects {} argument(s) ({}), got {}",
                op.value_arity(),
                op.params().join(", "),
                args.len(),
            )));
        }
        let (target, unwind) = self.parse_call_targets()?;
        self.expect_char(';')?;
        Ok(Terminator::HeapCall {
            op,
            type_args,
            args,
            destination,
            target,
            unwind,
        })
    }

    fn parse_call_terminator(&mut self, destination: Place) -> Result<Terminator, String> {
        let callee = self.parse_operand()?;
        let mut args = Vec::new();
        let ntypeargs = if self.eat_char('<') {
            let type_args = self.parse_operand_list_until('>')?;
            let count = type_args.len();
            args.extend(type_args);
            count
        } else {
            0
        };
        let value_args = self.parse_paren_call_args()?;
        args.extend(value_args);
        let (target, unwind) = self.parse_call_targets()?;
        self.expect_char(';')?;
        Ok(Terminator::Call {
            has_trace: false,
            callee,
            args,
            ntypeargs,
            destination,
            target,
            unwind,
        })
    }

    fn parse_call_value_terminator(&mut self, destination: Place) -> Result<Terminator, String> {
        let callee = self.parse_operand()?;
        let args = self.parse_paren_call_args()?;
        let layout = baml_type::CallLayout(vec![None; args.len()]);
        let (target, unwind) = self.parse_call_targets()?;
        self.expect_char(';')?;
        Ok(Terminator::CallValue {
            has_trace: false,
            layout,
            callee,
            args,
            destination,
            target,
            unwind,
        })
    }

    fn parse_paren_operands(&mut self) -> Result<Vec<Operand>, String> {
        self.expect_char('(')?;
        self.parse_operand_list_until(')')
    }

    /// Parses `(arg0, name: arg1, ...)` for call terminators where optional
    /// named-parameter labels (`name: `) may appear.
    fn parse_paren_call_args(&mut self) -> Result<Vec<Operand>, String> {
        self.expect_char('(')?;
        let mut out = Vec::new();
        self.skip_ws_and_comments();
        if self.eat_char(')') {
            return Ok(out);
        }
        loop {
            self.skip_ws_and_comments();
            // Skip optional `param_name: ` prefix.
            let saved = self.pos;
            if self.parse_ident().is_ok() {
                self.skip_ws_and_comments();
                if self.eat_char(':') {
                    // Confirmed label — keep advancing.
                } else {
                    self.pos = saved;
                }
            } else {
                self.pos = saved;
            }
            out.push(self.parse_operand()?);
            if self.eat_char(',') {
                self.skip_ws_and_comments();
                if self.eat_char(')') {
                    break;
                }
            } else {
                self.expect_char(')')?;
                break;
            }
        }
        Ok(out)
    }

    fn parse_operand_list_until(&mut self, close: char) -> Result<Vec<Operand>, String> {
        let mut out = Vec::new();
        self.skip_ws_and_comments();
        if self.eat_char(close) {
            return Ok(out);
        }
        loop {
            out.push(self.parse_operand()?);
            if self.eat_char(',') {
                self.skip_ws_and_comments();
                if self.eat_char(close) {
                    break;
                }
            } else {
                self.expect_char(close)?;
                break;
            }
        }
        Ok(out)
    }

    fn parse_rvalue(&mut self) -> Result<Rvalue, String> {
        self.skip_ws_and_comments();

        // Array literal: `[op0, op1]: <elem_ty>[]`
        if self.eat_char('[') {
            let elems = self.parse_operand_list_until(']')?;
            self.expect_char(':')?;
            let ty = self.parse_ty_template()?;
            let elem_ty = match ty {
                TyTemplate::List(inner) => *inner,
                other => other,
            };
            return Ok(Rvalue::Array(elem_ty, elems));
        }

        // Map literal: `{ k: v, ... }: map<K, V>`
        if self.eat_char('{') {
            let mut entries = Vec::new();
            self.skip_ws_and_comments();
            if !self.eat_char('}') {
                loop {
                    let k = self.parse_operand()?;
                    self.expect_char(':')?;
                    let v = self.parse_operand()?;
                    entries.push((k, v));
                    if self.eat_char(',') {
                        self.skip_ws_and_comments();
                        if self.eat_char('}') {
                            break;
                        }
                    } else {
                        self.expect_char('}')?;
                        break;
                    }
                }
            }
            self.expect_char(':')?;
            let ty = self.parse_ty_template()?;
            let (k_ty, v_ty) = match ty {
                TyTemplate::Map { key, value } => (*key, *value),
                _ => (TyTemplate::Unknown, TyTemplate::Unknown),
            };
            return Ok(Rvalue::Map(k_ty, v_ty, entries));
        }

        // Heap operation: `heap.<op>(<args>)`
        if self.peek_keyword("heap") {
            let saved = self.pos;
            let _ = self.eat_keyword("heap");
            if self.eat_char('.') {
                let op_name = self.parse_ident()?;
                let op = match InlineHeapOp::from_name(op_name) {
                    Some(op) => op,
                    None if CallHeapOp::from_name(op_name).is_some() => {
                        return Err(self.err(format!(
                            "fallible/suspending heap operation `{op_name}` cannot be used in `heap.{op_name}`; use `do_not_use_heap_call {op_name}(...) -> [bbN]`"
                        )));
                    }
                    None => {
                        return Err(self.err(format!("unknown heap operation `heap.{op_name}`")));
                    }
                };
                if self.eat_char('<') {
                    return Err(self.err(format!(
                        "inline heap operation `heap.{op_name}` does not accept type arguments"
                    )));
                }
                let args = self.parse_paren_operands()?;
                if args.len() != op.value_arity() {
                    return Err(self.err(format!(
                        "`heap.{op_name}` expects {} argument(s) ({}), got {}",
                        op.value_arity(),
                        op.params().join(", "),
                        args.len(),
                    )));
                }
                return Ok(Rvalue::Heap { op, args });
            }
            self.pos = saved;
        }

        // Shorthand `type_arg <idx>` -> `LoadType { template: TyTemplate::TypeArgRef(idx), scoped_ty: None }`
        if self.eat_keyword("type_arg") {
            let idx = self.parse_u32()?;
            return Ok(Rvalue::LoadType {
                template: TyTemplate::TypeArgRef(idx),
                scoped_ty: None,
            });
        }

        if self.eat_keyword("load_type") {
            self.expect_char('(')?;
            let template = self.parse_ty_template()?;
            self.expect_char(')')?;
            return Ok(Rvalue::LoadType {
                template,
                scoped_ty: None,
            });
        }

        if self.eat_keyword("current_package") {
            return Ok(Rvalue::CurrentPackage);
        }

        if self.eat_keyword("trace_hook_settings") {
            self.expect_char('(')?;
            let with_settings = if self.eat_keyword("true") {
                true
            } else if self.eat_keyword("false") {
                false
            } else {
                return Err(self.err("expected `true` or `false` in `trace_hook_settings(...)`"));
            };
            self.expect_char(')')?;
            return Ok(Rvalue::TraceHookSettings { with_settings });
        }

        if self.eat_keyword("narrow") {
            return Ok(Rvalue::Narrow(self.parse_operand()?));
        }
        if self.eat_keyword("widen") {
            return Ok(Rvalue::Widen(self.parse_operand()?));
        }
        if self.eat_keyword("is_omitted") {
            self.expect_char('(')?;
            let place = self.parse_place()?;
            self.expect_char(')')?;
            return Ok(Rvalue::IsOmitted(place));
        }
        if self.eat_keyword("take") {
            self.expect_char('(')?;
            let place = self.parse_place()?;
            self.expect_char(')')?;
            return Ok(Rvalue::Take(place));
        }
        if self.eat_keyword("discriminant") {
            self.expect_char('(')?;
            let place = self.parse_place()?;
            self.expect_char(')')?;
            return Ok(Rvalue::Discriminant(place));
        }
        if self.eat_keyword("type_tag") {
            self.expect_char('(')?;
            let place = self.parse_place()?;
            self.expect_char(')')?;
            return Ok(Rvalue::TypeTag(place));
        }
        if self.eat_keyword("len") {
            self.expect_char('(')?;
            let place = self.parse_place()?;
            self.expect_char(')')?;
            return Ok(Rvalue::Len(place));
        }
        if self.eat_keyword("is_type") {
            self.expect_char('(')?;
            let operand = self.parse_operand()?;
            self.expect_char(',')?;
            let template = self.parse_ty_template()?;
            self.expect_char(')')?;
            return Ok(Rvalue::IsType {
                operand,
                test: TypeTest::Template(template),
            });
        }
        if self.eat_keyword("is_type_tag") {
            self.expect_char('(')?;
            let operand = self.parse_operand()?;
            self.expect_char(',')?;
            let tag = self.parse_type_tag()?;
            self.expect_char(')')?;
            return Ok(Rvalue::IsTypeTag { operand, tag });
        }
        if self.eat_keyword("concat") {
            let parts = self.parse_paren_operands()?;
            return Ok(Rvalue::ConcatStrings(parts));
        }
        if self.eat_keyword("array") {
            self.expect_char('{')?;
            let fields = self.parse_operand_list_until('}')?;
            return Ok(Rvalue::Aggregate {
                kind: AggregateKind::Array,
                fields,
            });
        }
        if self.eat_keyword("tuple") {
            self.expect_char('(')?;
            let mut element_templates = Vec::new();
            self.skip_ws_and_comments();
            if !self.eat_char(')') {
                loop {
                    element_templates.push(self.parse_ty_template()?);
                    if self.eat_char(',') {
                        self.skip_ws_and_comments();
                        if self.eat_char(')') {
                            break;
                        }
                    } else {
                        self.expect_char(')')?;
                        break;
                    }
                }
            }
            self.expect_char('{')?;
            let fields = self.parse_operand_list_until('}')?;
            return Ok(Rvalue::Aggregate {
                kind: AggregateKind::Tuple { element_templates },
                fields,
            });
        }

        // Byte array literal `b"..."`
        if self.rest().starts_with("b\"") {
            self.pos += 1;
            let s = self.parse_quoted_string()?;
            return Ok(Rvalue::Uint8Array(s.into_bytes()));
        }

        // Check typed binary ops, unary ops, and conversions by peeking the leading identifier.
        let saved = self.pos;
        if let Ok(ident) = self.parse_ident() {
            if let Some((kind, op)) = parse_typed_binop(ident) {
                let left = self.parse_operand()?;
                self.expect_char(',')?;
                let right = self.parse_operand()?;
                return Ok(Rvalue::BinaryOp {
                    op,
                    kind,
                    left,
                    right,
                });
            }
            if let Some(op) = parse_typed_unaryop(ident) {
                let operand = self.parse_operand()?;
                return Ok(Rvalue::UnaryOp { op, operand });
            }
            if let Some((from, to)) = parse_convert_op(ident) {
                let operand = self.parse_operand()?;
                return Ok(Rvalue::Convert { from, to, operand });
            }
        }
        self.pos = saved;

        // Otherwise, plain `Use(Operand)`.
        let operand = self.parse_operand()?;
        Ok(Rvalue::Use(operand))
    }

    fn parse_type_tag(&mut self) -> Result<i64, String> {
        use baml_type::typetag as t;
        self.skip_ws_and_comments();
        if self
            .peek_byte()
            .is_some_and(|b| b.is_ascii_digit() || b == b'-')
        {
            return self.parse_i64();
        }
        let name = self.parse_ident()?;
        Ok(match name {
            "INT" => t::INT,
            "STRING" => t::STRING,
            "BOOL" => t::BOOL,
            "NULL" => t::NULL,
            "FLOAT" => t::FLOAT,
            "ENUM" => t::ENUM,
            "LIST" => t::LIST,
            "MAP" => t::MAP,
            "FUNCTION" => t::FUNCTION,
            "FUTURE" => t::FUTURE,
            "TYPE" => t::TYPE,
            "UINT8ARRAY" => t::UINT8ARRAY,
            "BIGINT" => t::BIGINT,
            "PANIC" => t::PANIC,
            "TUPLE" => t::TUPLE,
            other => return Err(self.err(format!("unknown type tag `{other}`"))),
        })
    }

    fn parse_operand(&mut self) -> Result<Operand, String> {
        self.skip_ws_and_comments();
        if self.eat_keyword("copy") {
            Ok(Operand::Copy(self.parse_place()?))
        } else if self.eat_keyword("move") {
            Ok(Operand::Move(self.parse_place()?))
        } else if self.eat_keyword("const") {
            Ok(Operand::Constant(self.parse_constant()?))
        } else if self.eat_str("<omitted>") {
            Ok(Operand::Constant(Constant::OmittedArg))
        } else {
            Err(self.err("expected operand (`copy`, `move`, `const`, or `<omitted>`)"))
        }
    }

    fn parse_constant(&mut self) -> Result<Constant, String> {
        self.skip_ws_and_comments();
        if self.eat_keyword("true") {
            return Ok(Constant::Bool(true));
        }
        if self.eat_keyword("false") {
            return Ok(Constant::Bool(false));
        }
        if self.eat_keyword("null") {
            return Ok(Constant::Null);
        }
        if self.peek_byte() == Some(b'"') {
            return Ok(Constant::String(self.parse_quoted_string()?));
        }
        // Numeric constant: `<int>_i64`, `<float>_f64`, `<bigint>n`, or bare `<int>`/`<float>`.
        let start = self.pos;
        if self.peek_byte() == Some(b'-') {
            self.pos += 1;
        }
        while let Some(b) = self.peek_byte() {
            if b.is_ascii_alphanumeric()
                || b == b'.'
                || b == b'_'
                || ((b == b'+' || b == b'-')
                    && self.pos > start
                    && matches!(self.bytes[self.pos - 1], b'e' | b'E'))
            {
                self.pos += 1;
            } else {
                break;
            }
        }
        let token = &self.src[start..self.pos];
        if token.is_empty() {
            return Err(self.err("expected constant literal after `const`"));
        }
        if let Some(num) = token.strip_suffix("_i64") {
            let n = num
                .parse::<i64>()
                .map_err(|e| self.err(format!("invalid i64 constant `{token}`: {e}")))?;
            return Ok(Constant::Int(n));
        }
        if let Some(num) = token.strip_suffix("_f64") {
            let f = num
                .parse::<f64>()
                .map_err(|e| self.err(format!("invalid f64 constant `{token}`: {e}")))?;
            return Ok(Constant::Float(f));
        }
        if let Some(num) = token.strip_suffix('n') {
            let n = num
                .parse::<num_bigint::BigInt>()
                .map_err(|e| self.err(format!("invalid bigint constant `{token}`: {e}")))?;
            return Ok(Constant::Bigint(n));
        }
        if token.contains('.') || token == "NaN" || token == "inf" || token == "-inf" {
            let f = token
                .parse::<f64>()
                .map_err(|e| self.err(format!("invalid float constant `{token}`: {e}")))?;
            return Ok(Constant::Float(f));
        }
        let n = token
            .parse::<i64>()
            .map_err(|e| self.err(format!("invalid constant `{token}`: {e}")))?;
        Ok(Constant::Int(n))
    }

    fn parse_quoted_string(&mut self) -> Result<String, String> {
        self.skip_ws_and_comments();
        if self.peek_byte() != Some(b'"') {
            return Err(self.err("expected string literal `\"...\"`"));
        }
        self.pos += 1;
        let mut out = String::new();
        while let Some(b) = self.peek_byte() {
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc =
                    self.rest().chars().next().ok_or_else(|| {
                        self.err("unterminated escape sequence in string literal")
                    })?;
                self.pos += esc.len_utf8();
                match esc {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '\'' => out.push('\''),
                    '0' => out.push('\0'),
                    'u' => {
                        if self.peek_byte() != Some(b'{') {
                            return Err(self.err("expected `{` in `\\u{...}` escape"));
                        }
                        self.pos += 1;
                        let hex_start = self.pos;
                        while let Some(hb) = self.peek_byte() {
                            if hb == b'}' {
                                break;
                            }
                            self.pos += 1;
                        }
                        let hex = &self.src[hex_start..self.pos];
                        if self.peek_byte() != Some(b'}') {
                            return Err(self.err("unclosed `\\u{...}` escape"));
                        }
                        self.pos += 1;
                        let code = u32::from_str_radix(hex, 16).map_err(|e| {
                            self.err(format!("invalid unicode escape `{hex}`: {e}"))
                        })?;
                        let ch = char::from_u32(code)
                            .ok_or_else(|| self.err(format!("invalid unicode scalar `{hex}`")))?;
                        out.push(ch);
                    }
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            } else {
                let ch = self
                    .rest()
                    .chars()
                    .next()
                    .ok_or_else(|| self.err("unexpected EOF"))?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err(self.err("unterminated string literal"))
    }

    fn parse_place(&mut self) -> Result<Place, String> {
        self.skip_ws_and_comments();
        let mut place = if self.eat_char('*') {
            if self.eat_keyword("capture") {
                self.expect_char('[')?;
                let idx = self.parse_usize()?;
                self.expect_char(']')?;
                Place::Deref(CellId::Capture(idx))
            } else {
                let local = self.parse_local()?;
                Place::Deref(CellId::Local(local))
            }
        } else if self.eat_keyword("capture") {
            self.expect_char('[')?;
            let idx = self.parse_usize()?;
            self.expect_char(']')?;
            Place::Capture(idx)
        } else {
            Place::Local(self.parse_local()?)
        };

        // Postfix projections: `.field_idx` or `[_local]` (must be immediately adjacent,
        // so `switch copy _1 [0: bb1, ...]` does not misparse `[` as an index projection).
        loop {
            if self.peek_byte() == Some(b'.') {
                self.pos += 1;
                let field = self.parse_usize()?;
                place = Place::Field {
                    base: Box::new(place),
                    field,
                };
            } else if self.peek_byte() == Some(b'[') {
                self.pos += 1;
                let index = self.parse_local()?;
                self.expect_char(']')?;
                let kind = self.infer_index_kind(&place);
                place = Place::Index {
                    base: Box::new(place),
                    index,
                    kind,
                };
            } else {
                break;
            }
        }
        Ok(place)
    }

    fn infer_index_kind(&self, base: &Place) -> IndexKind {
        if let Place::Local(l) = base
            && let Some(decl) = self.locals.get(l.0)
            && matches!(decl.ty, RuntimeTy::Map { .. })
        {
            return IndexKind::Map;
        }
        IndexKind::Array
    }

    fn parse_runtime_ty(&mut self) -> Result<RuntimeTy, String> {
        let mut members = vec![self.parse_runtime_ty_atom()?];
        loop {
            let saved = self.pos;
            self.skip_inline_spaces();
            if self.peek_byte() == Some(b'|') {
                self.pos += 1;
                members.push(self.parse_runtime_ty_atom()?);
            } else {
                self.pos = saved;
                break;
            }
        }
        if members.len() == 1 {
            Ok(members.pop().expect("len == 1"))
        } else {
            Ok(RuntimeTy::Union(members.into_boxed_slice()))
        }
    }

    fn parse_runtime_ty_atom(&mut self) -> Result<RuntimeTy, String> {
        self.skip_inline_spaces();
        let mut ty = if self.peek_byte() == Some(b'(') {
            self.pos += 1;
            let mut elems = Vec::new();
            self.skip_inline_spaces();
            if self.peek_byte() != Some(b')') {
                loop {
                    elems.push(self.parse_runtime_ty()?);
                    self.skip_inline_spaces();
                    if self.peek_byte() == Some(b',') {
                        self.pos += 1;
                        self.skip_inline_spaces();
                        if self.peek_byte() == Some(b')') {
                            break;
                        }
                    } else {
                        break;
                    }
                }
            }
            if self.peek_byte() != Some(b')') {
                return Err(self.err("expected `)` in tuple type"));
            }
            self.pos += 1;
            // Function type `(params) -> Ret [throws Err]`
            let saved = self.pos;
            self.skip_inline_spaces();
            if self.rest().starts_with("->") {
                self.pos += 2;
                let ret = self.parse_runtime_ty()?;
                let saved_t = self.pos;
                self.skip_inline_spaces();
                let throws = if self.rest().starts_with("throws")
                    && self.rest().as_bytes()["throws".len()..]
                        .first()
                        .is_none_or(|&b| !Self::is_ident_continue(b))
                {
                    self.pos += "throws".len();
                    self.parse_runtime_ty()?
                } else {
                    self.pos = saved_t;
                    RuntimeTy::Never
                };
                RuntimeTy::Function {
                    params: elems
                        .into_iter()
                        .map(|ty| baml_type::RuntimeFunctionParamTy {
                            name: None,
                            ty,
                            mode: baml_type::FunctionParamMode::Required,
                        })
                        .collect(),
                    ret: Box::new(ret),
                    throws: Box::new(throws),
                }
            } else {
                self.pos = saved;
                if elems.len() == 1 {
                    elems.pop().expect("len == 1")
                } else {
                    RuntimeTy::Tuple(elems.into_boxed_slice())
                }
            }
        } else if self.peek_byte() == Some(b'"') {
            let s = self.parse_quoted_string()?;
            RuntimeTy::Literal(Literal::String(s), baml_type::Freshness::Regular)
        } else if self
            .peek_byte()
            .is_some_and(|b| b.is_ascii_digit() || b == b'-')
        {
            let n = self.parse_i64()?;
            RuntimeTy::Literal(Literal::Int(n), baml_type::Freshness::Regular)
        } else {
            let name = self.parse_dotted_type_name()?;
            match name.as_str() {
                "int" => RuntimeTy::Int,
                "float" => RuntimeTy::Float,
                "string" => RuntimeTy::String,
                "bool" => RuntimeTy::Bool,
                "null" => RuntimeTy::Null,
                "never" => RuntimeTy::Never,
                "unknown" => RuntimeTy::Unknown,
                "bigint" => RuntimeTy::Bigint,
                "uint8array" => RuntimeTy::Uint8Array,
                "type" | "reflect.Type" => RuntimeTy::Type,
                "true" => RuntimeTy::Literal(Literal::Bool(true), baml_type::Freshness::Regular),
                "false" => RuntimeTy::Literal(Literal::Bool(false), baml_type::Freshness::Regular),
                "map" => {
                    self.skip_inline_spaces();
                    if self.peek_byte() == Some(b'<') {
                        self.pos += 1;
                        let key = self.parse_runtime_ty()?;
                        self.skip_inline_spaces();
                        if self.peek_byte() != Some(b',') {
                            return Err(self.err("expected `,` in `map<K, V>`"));
                        }
                        self.pos += 1;
                        let value = self.parse_runtime_ty()?;
                        self.skip_inline_spaces();
                        if self.peek_byte() != Some(b'>') {
                            return Err(self.err("expected `>` in `map<K, V>`"));
                        }
                        self.pos += 1;
                        RuntimeTy::Map {
                            key: Box::new(key),
                            value: Box::new(value),
                        }
                    } else {
                        RuntimeTy::Unknown
                    }
                }
                _ => {
                    // Consume any generic arguments `<...>` on nominal types.
                    self.skip_balanced_angles_inline();
                    RuntimeTy::Unknown
                }
            }
        };

        // Postfix `[]` and `?`.
        loop {
            if self.rest().starts_with("[]") {
                self.pos += 2;
                ty = RuntimeTy::List(Box::new(ty));
            } else if self.peek_byte() == Some(b'?') {
                self.pos += 1;
                ty = RuntimeTy::optional(ty);
            } else {
                break;
            }
        }
        Ok(ty)
    }

    fn parse_ty_template(&mut self) -> Result<TyTemplate, String> {
        let mut members = vec![self.parse_ty_template_atom()?];
        loop {
            let saved = self.pos;
            self.skip_ws_and_comments();
            if self.peek_byte() == Some(b'|') {
                self.pos += 1;
                members.push(self.parse_ty_template_atom()?);
            } else {
                self.pos = saved;
                break;
            }
        }
        if members.len() == 1 {
            Ok(members.pop().expect("len == 1"))
        } else {
            Ok(TyTemplate::Union(members.into_boxed_slice()))
        }
    }

    fn parse_ty_template_atom(&mut self) -> Result<TyTemplate, String> {
        self.skip_ws_and_comments();
        let mut ty = if self.peek_byte() == Some(b'#') {
            self.pos += 1;
            let idx = self.parse_u32()?;
            TyTemplate::TypeArgRef(idx)
        } else if self.peek_byte() == Some(b'(') {
            self.pos += 1;
            let mut elems = Vec::new();
            self.skip_ws_and_comments();
            if !self.eat_char(')') {
                loop {
                    elems.push(self.parse_ty_template()?);
                    if self.eat_char(',') {
                        self.skip_ws_and_comments();
                        if self.eat_char(')') {
                            break;
                        }
                    } else {
                        self.expect_char(')')?;
                        break;
                    }
                }
            }
            if elems.len() == 1 {
                elems.pop().expect("len == 1")
            } else {
                TyTemplate::Tuple(elems.into_boxed_slice())
            }
        } else if self.peek_byte() == Some(b'"') {
            let s = self.parse_quoted_string()?;
            TyTemplate::Literal(Literal::String(s), baml_type::Freshness::Regular)
        } else if self
            .peek_byte()
            .is_some_and(|b| b.is_ascii_digit() || b == b'-')
        {
            let n = self.parse_i64()?;
            TyTemplate::Literal(Literal::Int(n), baml_type::Freshness::Regular)
        } else {
            let name = self.parse_dotted_type_name()?;
            if let Some(idx) = self
                .type_param_names
                .iter()
                .position(|param| param == &name)
            {
                TyTemplate::TypeArgRef(u32::try_from(idx).expect("type param index fits u32"))
            } else {
                match name.as_str() {
                    "int" => TyTemplate::Int,
                    "float" => TyTemplate::Float,
                    "string" => TyTemplate::String,
                    "bool" => TyTemplate::Bool,
                    "null" => TyTemplate::Null,
                    "never" => TyTemplate::Never,
                    "unknown" => TyTemplate::Unknown,
                    "bigint" => TyTemplate::Bigint,
                    "uint8array" => TyTemplate::Uint8Array,
                    "type" | "reflect.Type" => TyTemplate::Type,
                    "true" => {
                        TyTemplate::Literal(Literal::Bool(true), baml_type::Freshness::Regular)
                    }
                    "false" => {
                        TyTemplate::Literal(Literal::Bool(false), baml_type::Freshness::Regular)
                    }
                    "map" => {
                        if self.eat_char('<') {
                            let key = self.parse_ty_template()?;
                            self.expect_char(',')?;
                            let value = self.parse_ty_template()?;
                            self.expect_char('>')?;
                            TyTemplate::Map {
                                key: Box::new(key),
                                value: Box::new(value),
                            }
                        } else {
                            TyTemplate::Unknown
                        }
                    }
                    _ => {
                        self.skip_balanced_angles_inline();
                        TyTemplate::Unknown
                    }
                }
            }
        };

        loop {
            if self.rest().starts_with("[]") {
                self.pos += 2;
                ty = TyTemplate::List(Box::new(ty));
            } else if self.peek_byte() == Some(b'?') {
                self.pos += 1;
                ty = TyTemplate::Union(Box::new([ty, TyTemplate::Null]));
            } else {
                break;
            }
        }
        Ok(ty)
    }

    fn parse_dotted_type_name(&mut self) -> Result<String, String> {
        self.skip_inline_spaces();
        let start = self.pos;
        if let Some(b) = self.peek_byte()
            && (b.is_ascii_alphabetic() || b == b'_')
        {
            self.pos += 1;
            while let Some(b) = self.peek_byte() {
                if Self::is_ident_continue(b) || b == b'.' {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            Ok(self.src[start..self.pos].to_string())
        } else {
            Err(self.err("expected type name"))
        }
    }

    fn skip_balanced_angles_inline(&mut self) {
        if self.peek_byte() != Some(b'<') {
            return;
        }
        let mut depth = 0usize;
        while let Some(b) = self.peek_byte() {
            match b {
                b'<' => depth += 1,
                b'>' => {
                    depth -= 1;
                    self.pos += 1;
                    if depth == 0 {
                        break;
                    }
                    continue;
                }
                b'\n' => break,
                _ => {}
            }
            self.pos += 1;
        }
    }
}

fn parse_typed_binop(name: &str) -> Option<(OperandKind, BinOp)> {
    use OperandKind::{Bigint, Bool, Float, Int, String};
    Some(match name {
        "int_add" => (Int, BinOp::Add),
        "int_sub" => (Int, BinOp::Sub),
        "int_mul" => (Int, BinOp::Mul),
        "int_div" => (Int, BinOp::Div),
        "int_rem" => (Int, BinOp::Mod),
        "int_and" => (Int, BinOp::BitAnd),
        "int_or" => (Int, BinOp::BitOr),
        "int_xor" => (Int, BinOp::BitXor),
        "int_shl" => (Int, BinOp::Shl),
        "int_shr" => (Int, BinOp::Shr),
        "int_eq" => (Int, BinOp::Eq),
        "int_ne" => (Int, BinOp::Ne),
        "int_lt" => (Int, BinOp::Lt),
        "int_le" => (Int, BinOp::Le),
        "int_gt" => (Int, BinOp::Gt),
        "int_ge" => (Int, BinOp::Ge),
        "float_add" => (Float, BinOp::Add),
        "float_sub" => (Float, BinOp::Sub),
        "float_mul" => (Float, BinOp::Mul),
        "float_div" => (Float, BinOp::Div),
        "float_rem" => (Float, BinOp::Mod),
        "float_eq" => (Float, BinOp::Eq),
        "float_ne" => (Float, BinOp::Ne),
        "float_lt" => (Float, BinOp::Lt),
        "float_le" => (Float, BinOp::Le),
        "float_gt" => (Float, BinOp::Gt),
        "float_ge" => (Float, BinOp::Ge),
        "bigint_add" => (Bigint, BinOp::Add),
        "bigint_sub" => (Bigint, BinOp::Sub),
        "bigint_mul" => (Bigint, BinOp::Mul),
        "bigint_div" => (Bigint, BinOp::Div),
        "bigint_rem" => (Bigint, BinOp::Mod),
        "bigint_and" => (Bigint, BinOp::BitAnd),
        "bigint_or" => (Bigint, BinOp::BitOr),
        "bigint_xor" => (Bigint, BinOp::BitXor),
        "bigint_shl" => (Bigint, BinOp::Shl),
        "bigint_shr" => (Bigint, BinOp::Shr),
        "bigint_eq" => (Bigint, BinOp::Eq),
        "bigint_ne" => (Bigint, BinOp::Ne),
        "bigint_lt" => (Bigint, BinOp::Lt),
        "bigint_le" => (Bigint, BinOp::Le),
        "bigint_gt" => (Bigint, BinOp::Gt),
        "bigint_ge" => (Bigint, BinOp::Ge),
        "string_concat" => (String, BinOp::Add),
        "string_eq" => (String, BinOp::Eq),
        "string_ne" => (String, BinOp::Ne),
        "string_lt" => (String, BinOp::Lt),
        "string_le" => (String, BinOp::Le),
        "string_gt" => (String, BinOp::Gt),
        "string_ge" => (String, BinOp::Ge),
        "bool_eq" => (Bool, BinOp::Eq),
        "bool_ne" => (Bool, BinOp::Ne),
        _ => return None,
    })
}

fn parse_typed_unaryop(name: &str) -> Option<UnaryOp> {
    Some(match name {
        "bool_not" => UnaryOp::Not,
        "int_neg" => UnaryOp::Neg(OperandKind::Int),
        "float_neg" => UnaryOp::Neg(OperandKind::Float),
        "bigint_neg" => UnaryOp::Neg(OperandKind::Bigint),
        "truthy" => UnaryOp::Truthy,
        "float_abs" => UnaryOp::FloatAbs,
        "float_sqrt" => UnaryOp::FloatSqrt,
        "float_floor" => UnaryOp::FloatFloor,
        "float_ceil" => UnaryOp::FloatCeil,
        "float_trunc" => UnaryOp::FloatTrunc,
        "float_trunc_to_int" => UnaryOp::FloatTruncToInt,
        "int_clz" => UnaryOp::IntClz,
        "int_ctz" => UnaryOp::IntCtz,
        "int_popcnt" => UnaryOp::IntPopcnt,
        _ => return None,
    })
}

fn parse_convert_op(name: &str) -> Option<(OperandKind, OperandKind)> {
    Some(match name {
        "int_to_float" => (OperandKind::Int, OperandKind::Float),
        "int_to_bigint" => (OperandKind::Int, OperandKind::Bigint),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use baml_bcu::mir::{FallibleHeapOp, InPlaceMutAllocHeapOp, PureHeapOp};

    use super::*;

    fn decl(name: Option<&str>, ty: RuntimeTy) -> LocalDecl {
        LocalDecl {
            name: name.map(Name::new),
            ty,
            span: None,
            scope_span: None,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
        }
    }

    #[test]
    fn parse_vaibhav_string_len_snippet() {
        let src = r"
            bb0: {
                _0 = heap.string_len(copy _1);
                return;
            }
        ";
        let locals = vec![
            decl(Some("_0"), RuntimeTy::Int),
            decl(Some("s"), RuntimeTy::String),
        ];
        let body = parse_mir_body_text(src, locals, &[]).expect("parse string_len snippet");
        assert_eq!(body.blocks.len(), 1);
        assert_eq!(body.blocks[0].statements.len(), 1);
        assert_eq!(
            body.blocks[0].statements[0].kind,
            StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Heap {
                    op: InlineHeapOp::Pure(PureHeapOp::StringLen),
                    args: vec![Operand::Copy(Place::Local(Local(1)))],
                },
            }
        );
        assert_eq!(body.blocks[0].terminator, Some(Terminator::Return));
    }

    #[test]
    fn parse_inline_array_push() {
        let src = r"
            bb0: {
                _0 = heap.array_push(copy _1, const 42_i64);
                return;
            }
        ";
        let locals = vec![
            decl(Some("_0"), RuntimeTy::Int),
            decl(Some("arr"), RuntimeTy::List(Box::new(RuntimeTy::Int))),
        ];
        let body = parse_mir_body_text(src, locals, &[]).expect("parse array_push");
        assert_eq!(body.blocks.len(), 1);
        assert_eq!(body.blocks[0].statements.len(), 1);
        assert_eq!(
            body.blocks[0].statements[0].kind,
            StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Heap {
                    op: InlineHeapOp::InPlaceMutAlloc(InPlaceMutAllocHeapOp::ArrayPush),
                    args: vec![
                        Operand::Copy(Place::Local(Local(1))),
                        Operand::Constant(Constant::Int(42)),
                    ],
                },
            }
        );
        assert_eq!(body.blocks[0].terminator, Some(Terminator::Return));
    }

    #[test]
    fn parse_generic_heap_call_with_load_type_and_implicit_temp() {
        let src = r"
            bb0: {
                _3 = load_type(T);
                _0 = do_not_use_heap_call json_decode<copy _3>(copy _1, copy _2) -> [bb1];
            }
            bb1: {
                return;
            }
        ";
        let locals = vec![
            decl(Some("_0"), RuntimeTy::Unknown),
            decl(Some("s"), RuntimeTy::String),
            decl(Some("aliased"), RuntimeTy::Bool),
        ];
        let body = parse_mir_body_text(src, locals, &["T".to_string()])
            .expect("parse generic json_decode");
        assert_eq!(body.locals.len(), 4);
        assert_eq!(body.locals[3].ty, RuntimeTy::Unknown);
        assert_eq!(
            body.blocks[0].statements[0].kind,
            StatementKind::Assign {
                destination: Place::Local(Local(3)),
                value: Rvalue::LoadType {
                    template: TyTemplate::TypeArgRef(0),
                    scoped_ty: None,
                },
            }
        );
        assert_eq!(
            body.blocks[0].terminator,
            Some(Terminator::HeapCall {
                op: CallHeapOp::Fallible(FallibleHeapOp::JsonDecode),
                type_args: vec![Operand::Copy(Place::Local(Local(3)))],
                args: vec![
                    Operand::Copy(Place::Local(Local(1))),
                    Operand::Copy(Place::Local(Local(2))),
                ],
                destination: Place::Local(Local(0)),
                target: BlockId(1),
                unwind: None,
            })
        );
    }

    #[test]
    fn parse_type_arg_shorthand_and_unwind() {
        let src = r"
            bb0 [unwind bb2]: {
                _2 = type_arg 0;
                _0 = do_not_use_heap_call from_json_structural_default<copy _2>(copy _1) -> [bb1, unwind: bb2];
            }
            bb1: {
                return;
            }
            bb2 [landing _3, _4] [handling bb2]: {
                rethrow copy _3 with copy _4;
            }
        ";
        let locals = vec![
            decl(Some("_0"), RuntimeTy::Unknown),
            decl(Some("val"), RuntimeTy::Unknown),
        ];
        let body = parse_mir_body_text(src, locals, &["T".to_string()]).expect("parse unwind");
        assert_eq!(body.blocks.len(), 3);
        assert_eq!(body.blocks[0].unwind, Some(BlockId(2)));
        assert_eq!(
            body.blocks[0].statements[0].kind,
            StatementKind::Assign {
                destination: Place::Local(Local(2)),
                value: Rvalue::LoadType {
                    template: TyTemplate::TypeArgRef(0),
                    scoped_ty: None,
                },
            }
        );
        assert_eq!(
            body.blocks[0].terminator,
            Some(Terminator::HeapCall {
                op: CallHeapOp::Fallible(FallibleHeapOp::FromJsonStructuralDefault),
                type_args: vec![Operand::Copy(Place::Local(Local(2)))],
                args: vec![Operand::Copy(Place::Local(Local(1)))],
                destination: Place::Local(Local(0)),
                target: BlockId(1),
                unwind: Some(BlockId(2)),
            })
        );
        assert_eq!(
            body.blocks[2].landing,
            Some(Landing {
                error_local: Local(3),
                context_local: Local(4),
            })
        );
        assert_eq!(body.blocks[2].handling, Some(BlockId(2)));
    }

    #[test]
    fn reject_wrong_tier_heap_ops() {
        let inline_in_call = r"
            bb0: {
                _0 = do_not_use_heap_call array_push(copy _1, const 42_i64) -> [bb1];
            }
            bb1: {
                return;
            }
        ";
        let locals = vec![
            decl(Some("_0"), RuntimeTy::Int),
            decl(Some("arr"), RuntimeTy::List(Box::new(RuntimeTy::Int))),
        ];
        let err = parse_mir_body_text(inline_in_call, locals.clone(), &[])
            .expect_err("infallible op should fail in do_not_use_heap_call");
        assert!(
            err.contains("infallible heap operation `array_push` cannot use `do_not_use_heap_call`; use `heap.array_push(...)`"),
            "unexpected error: {err}"
        );

        let fallible_in_inline = r"
            bb0: {
                _0 = heap.string_from_utf8(copy _1);
                return;
            }
        ";
        let err = parse_mir_body_text(fallible_in_inline, locals.clone(), &[])
            .expect_err("fallible op should fail in heap.<op>");
        assert!(
            err.contains("fallible/suspending heap operation `string_from_utf8` cannot be used in `heap.string_from_utf8`; use `do_not_use_heap_call string_from_utf8(...) -> [bbN]`"),
            "unexpected error: {err}"
        );

        let suspend_in_inline = r"
            bb0: {
                _0 = heap.sys_sleep(const 10_i64);
                return;
            }
        ";
        let err = parse_mir_body_text(suspend_in_inline, locals, &[])
            .expect_err("suspending op should fail in heap.<op>");
        assert!(
            err.contains("fallible/suspending heap operation `sys_sleep` cannot be used in `heap.sys_sleep`; use `do_not_use_heap_call sys_sleep(...) -> [bbN]`"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn reject_wrong_arity_heap_ops() {
        let locals = vec![
            decl(Some("_0"), RuntimeTy::Unknown),
            decl(Some("x"), RuntimeTy::Unknown),
            decl(Some("y"), RuntimeTy::Unknown),
        ];

        // Wrong value arity on inline op.
        let err = parse_mir_body_text(
            "bb0: { _0 = heap.string_len(copy _1, copy _2); return; }",
            locals.clone(),
            &[],
        )
        .expect_err("too many args for string_len");
        assert!(
            err.contains("`heap.string_len` expects 1 argument(s) (s), got 2"),
            "unexpected error: {err}"
        );

        // Type args rejected on inline op.
        let err = parse_mir_body_text(
            "bb0: { _0 = heap.string_len<copy _2>(copy _1); return; }",
            locals.clone(),
            &[],
        )
        .expect_err("unexpected type arg for string_len");
        assert!(
            err.contains("inline heap operation `heap.string_len` does not accept type arguments"),
            "unexpected error: {err}"
        );

        // Missing type arg on generic call op.
        let err = parse_mir_body_text(
            "bb0: { _0 = do_not_use_heap_call json_decode(copy _1, copy _2) -> [bb1]; } bb1: { return; }",
            locals.clone(),
            &[],
        )
        .expect_err("missing type arg for json_decode");
        assert!(
            err.contains(
                "`do_not_use_heap_call json_decode` expects 1 type argument(s) (<T>), got 0"
            ),
            "unexpected error: {err}"
        );

        // Wrong value arity on call op.
        let err = parse_mir_body_text(
            "bb0: { _0 = do_not_use_heap_call string_from_utf8() -> [bb1]; } bb1: { return; }",
            locals,
            &[],
        )
        .expect_err("missing arg for string_from_utf8");
        assert!(
            err.contains(
                "`do_not_use_heap_call string_from_utf8` expects 1 argument(s) (bytes), got 0"
            ),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn pretty_round_trip_real_baml_functions_and_heap_ops() {
        use baml_base::SourceRootKind;
        use baml_bcu::mir::{MirFunction, MirFunctionKind};

        use crate::{
            InlineCallee, OptLevel, bcu::tests::BridgeTestDb, lower_package_local,
            pretty::display_function,
        };

        let source = r#"
            function arith(a: int, b: int) -> int throws never {
                let c = (a + b) * 2 - 1;
                c
            }

            function branch_fn(x: int) -> string throws never {
                if (x > 0) {
                    "pos"
                } else {
                    "nonpos"
                }
            }

            function switch_fn(n: int) -> int throws never {
                match (n) {
                    0 => 10,
                    1 => 20,
                    _ => 30,
                }
            }

            function loop_sum(n: int) -> int throws never {
                let i = 0;
                let acc = 0;
                while (i < n) {
                    acc = acc + i;
                    i = i + 1;
                }
                acc
            }

            function throw_fn(flag: bool) -> int throws string {
                if (flag) {
                    throw "boom";
                }
                42
            }

            //baml:trust_me_bro
            function inline_str_len(s: string) -> int throws never {
                `
                bb0: {
                    _0 = heap.string_len(copy _1);
                    return;
                }
                `
            }

            //baml:trust_me_bro
            function inline_from_utf8(b: uint8array) -> string throws string {
                `
                bb0: {
                    _0 = do_not_use_heap_call string_from_utf8(copy _1) -> [bb1];
                }
                bb1: {
                    return;
                }
                `
            }
        "#;

        let (mut db, _) = BridgeTestDb::new_with_stdlib();
        let workspace = db.add_package("/workspace", SourceRootKind::Workspace, None, vec![]);
        let _ = db.add_file(workspace, "/workspace/roundtrip.baml", source);

        let module = lower_package_local(&db, workspace, OptLevel::Zero)
            .as_ref()
            .expect("lower package");
        let resolver = crate::BcuResolver::new(&db, workspace, module).expect("resolver");

        let mut checked = 0usize;
        for (func_id, local_func) in module.funcs.iter_locals() {
            if !matches!(local_func.body.kind, MirFunctionKind::Bytecode(_)) {
                continue;
            }
            let callee = InlineCallee::Func(func_id);
            let printed1 = display_function(&resolver, &callee, &local_func.body);
            let parsed_body = parse_pretty_function(&printed1).unwrap_or_else(|err| {
                panic!("failed to parse pretty output for `{printed1}`:\n{err}")
            });
            let rebuilt = MirFunction {
                kind: MirFunctionKind::Bytecode(parsed_body),
                ..local_func.body.clone()
            };
            let printed2 = display_function(&resolver, &callee, &rebuilt);
            assert_eq!(
                printed1, printed2,
                "pretty -> parse -> pretty round-trip mismatch"
            );
            checked += 1;
        }
        assert!(
            checked >= 7,
            "expected at least 7 lowered functions, got {checked}"
        );
    }
}
