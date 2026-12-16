// Step-through frames for the mir pages. Each entry: { title, frames: [{ title, note, html }] }.
import { pre, two, kv, mem, gens, qrow } from "./kit.js";

// Layout helpers: the frame area is about 690px wide, so long code lines need an uneven split or a stack.
const small = (html) => html.replaceAll('<ol class="lines"', '<ol class="lines" style="font-size:12px"');
const split = (cols, lt, l, rt, r) =>
  `<div class="split" style="grid-template-columns:${cols}"><div class="panel"><h6>${lt}</h6>${small(l)}</div><div class="panel"><h6>${rt}</h6>${small(r)}</div></div>`;
const stack = (tt, t, bt, b) => `<div class="panel" style="margin-bottom:10px"><h6>${tt}</h6>${t}</div><div class="panel"><h6>${bt}</h6>${b}</div>`;
const COLS = "1.25fr 1fr";

// ---------------------------------------------------------------------------------------------
// lower-if: the Rust on the left is abridged from lower_if in crates/baml_compiler2_mir/src/lower.rs.
// The block names on the right are the Rust variable names; the printer would show numbers.
// ---------------------------------------------------------------------------------------------
const LOWER_IF = `
// fn lower_if(&mut self, condition, then_branch,
//             else_branch, dest)
let bb_then = self.builder.create_block();
let bb_else = self.builder.create_block();
let bb_join = self.builder.create_block();

self.lower_condition(condition, bb_then, bb_else)?;

self.builder.set_current_block(bb_then);
self.lower_expr(then_branch, dest.clone())?;
self.builder.goto(bb_join);

self.builder.set_current_block(bb_else);
self.lower_expr(else_expr, dest)?;
self.builder.goto(bb_join);

self.builder.set_current_block(bb_join);`;

const IF_SRC = `let x = if (cond) { 1 } else { 2 };
x`;

// ---------------------------------------------------------------------------------------------
// lower-while: abridged from the AstStmt::While arm of lower_stmt in the same file.
// ---------------------------------------------------------------------------------------------
const LOWER_WHILE = `
// AstStmt::While { condition, body, .. } => {
let bb_cond = self.builder.create_block();
let bb_body = self.builder.create_block();
let bb_exit = self.builder.create_block();

self.builder.goto(bb_cond);

self.builder.set_current_block(bb_cond);
self.lower_condition(condition, bb_body, bb_exit)?;

self.builder.set_current_block(bb_body);
self.lower_expr(body, Place::local(body_temp))?;
self.builder.goto(bb_cond);

self.builder.set_current_block(bb_exit);`;

const CALL_MIR = `
bb0 [unwind bb2]: {
    _0 = call const fn user.risky(copy _1) -> [bb1, unwind: bb2];
}

bb1: {
    return;
}

bb2 [landing _2, _3] [handling bb2]: {
    _0 = const "caught";
    goto -> bb1;
}`;

const CALL_SRC = `function safe(x: int) -> string {
    risky(x) catch (e) {
        _ => "caught"
    }
}`;

// ---------------------------------------------------------------------------------------------
// fixpoint: a hand-worked trace. The order of the passes is the order in optimize_body.
// ---------------------------------------------------------------------------------------------
const FIX_SRC = `function price(a: int) -> int {
    let debug = false;
    let x = a * 2;
    if (debug) { x = x + 100; }
    x
}`;

const FIX_0 = `
bb0: {
    _2 = const false;           // debug
    _3 = int_mul copy _1, const 2_i64;  // x
    _4 = copy _2;
    branch copy _4 -> [bb1, bb2];
}
bb1: {
    _5 = copy _3;
    _3 = int_add copy _5, const 100_i64;
    goto -> bb2;
}
bb2: {
    _0 = copy _3;
    return;
}`;

const FIX_1 = `
bb0: {
    _2 = const false;
    _3 = int_mul copy _1, const 2_i64;
    _4 = const false;
    goto -> bb2;          // was: branch
}
bb1: {                  // unreachable now
    _5 = copy _3;
    _3 = int_add copy _5, const 100_i64;
    goto -> bb2;
}
bb2: {
    _0 = copy _3;
    return;
}`;

const FIX_2 = `
bb0: {
    _2 = const false;     // never read
    _3 = int_mul copy _1, const 2_i64;
    _4 = const false;     // never read
    goto -> bb2;
}
bb2: {
    _0 = copy _3;
    return;
}`;

const FIX_3 = `
bb0: {
    _3 = int_mul copy _1, const 2_i64;
    goto -> bb2;
}
bb2: {
    _0 = copy _3;
    return;
}`;

// ---------------------------------------------------------------------------------------------
// inline: the two bodies are hand-written in the printer's syntax. The "inlined" block tag is real.
// ---------------------------------------------------------------------------------------------
const INL_SRC = `function double(n: int) -> int { n * 2 }

function main(a: int) -> int {
    let d = double(a);
    d + 1
}`;

const INL_CALLEE = `
fn user.double(n: int) -> int {
  bb0: {
    _0 = int_mul copy _1, const 2_i64;
    return;
  }
}`;

const INL_CALLER_0 = `
fn user.main(a: int) -> int {
  bb0: {
    _2 = call const fn user.double(copy _1) -> [bb1];
  }
  bb1: {
    _0 = int_add copy _2, const 1_i64;
    return;
  }
}`;

const INL_CALLER_1 = `
fn user.main(a: int) -> int {
  bb0: {
    _3 = copy _1;        // argument -> parameter
    goto -> bb2;
  }
  bb2 [inlined user.double]: {
    _2 = int_mul copy _3, const 2_i64;
    goto -> bb1;         // was: return
  }
  bb1: {
    _0 = int_add copy _2, const 1_i64;
    return;
  }
}`;

const INL_CALLER_2 = `
fn user.main(a: int) -> int {
  bb0: {
    goto -> bb1;
  }
  bb1 [inlined user.double]: {
    _2 = int_mul copy _1, const 2_i64;
    goto -> bb2;
  }
  bb2: {
    _0 = int_add copy _2, const 1_i64;
    return;
  }
}`;

// ---------------------------------------------------------------------------------------------
// rotate: the "after" column is the real snapshot for simple_while_loop.
// The "before" column is reconstructed from the While lowering code.
// ---------------------------------------------------------------------------------------------
const ROT_BEFORE = `
bb0: {
    _1 = const 0_i64;
    goto -> bb1;
}
bb1: {              // header: the test
    _3 = copy _1;
    _2 = int_lt copy _3, const 10_i64;
    branch copy _2 -> [bb2, bb4];
}
bb2: {              // body
    _4 = copy _1;
    _1 = int_add copy _4, const 1_i64;
    goto -> bb1;    // back edge
}
bb4: {
    _0 = copy _1;
    return;
}`;

const ROT_AFTER = `
bb0: {
    _1 = const 0_i64;
    goto -> bb1;
}
bb1: {              // runs once, on entry
    _3 = copy _1;
    _2 = int_lt copy _3, const 10_i64;
    branch copy _2 -> [bb2, bb4];
}
bb2: {
    _4 = copy _1;
    _1 = int_add copy _4, const 1_i64;
    goto -> bb3;
}
bb3: {              // the copied test
    _6 = copy _1;
    _5 = int_lt copy _6, const 10_i64;
    branch copy _5 -> [bb2, bb4];
}
bb4: {
    _0 = copy _1;
    return;
}`;

// ---------------------------------------------------------------------------------------------
// scalar: hand-written in the printer's syntax. Class fields print as slot numbers: _3.0 is x.
// ---------------------------------------------------------------------------------------------
const SR_SRC = `class Point {
  x int
  y int
}

function norm2(a: int, b: int) -> int {
    let p = Point { x: a, y: b };
    p.x * p.x + p.y * p.y
}`;

const SR_0 = `
_3 = user.Point { copy _1, copy _2 };  // p
_4 = copy _3.0;                        // p.x
_5 = copy _3.0;                        // p.x
_6 = int_mul copy _4, copy _5;
_7 = copy _3.1;                        // p.y
_8 = copy _3.1;                        // p.y
_9 = int_mul copy _7, copy _8;
_0 = int_add copy _6, copy _9;
return;`;

const SR_1 = `
_10 = copy _1;        // local for slot 0 (x)
_11 = copy _2;        // local for slot 1 (y)
_4 = copy _10;
_5 = copy _10;
_6 = int_mul copy _4, copy _5;
_7 = copy _11;
_8 = copy _11;
_9 = int_mul copy _7, copy _8;
_0 = int_add copy _6, copy _9;
return;`;

const SR_2 = `
_3 = int_mul copy _1, copy _1;   // renumbered
_4 = int_mul copy _2, copy _2;
_0 = int_add copy _3, copy _4;
return;`;

const node = (name, state, why) => [name, state, why];

export const FRAMES_MIR = {
  "lower-if": {
    title: "Lowering one if expression into blocks, following lower_if (Rust abridged from lower.rs)",
    frames: [
      {
        title: "The input",
        note: "The lowering code has a <b>current block</b>: the block that new statements are appended to. Before the <code>if</code> it is <code>bb0</code>. <code>cond</code> is local <code>_1</code> and <code>x</code> is local <code>_2</code>. The compiler passes <code>_2</code> down as <code>dest</code>: the place where the value of the <code>if</code> must end up.",
        html: split(COLS, "BAML", pre(IF_SRC, [0]), "MIR so far", pre(`bb0: {\n  // current block, still open\n}`, [0])),
      },
      {
        title: "Create three empty blocks",
        note: "<code>create_block()</code> appends an empty block to the function and returns its number. Nothing points at these blocks yet. They are places to put code in a moment.",
        html: split(COLS, "lower_if", pre(LOWER_IF, [2, 3, 4]), "MIR so far", pre(`bb0: {\n}\nbb_then: {\n}\nbb_else: {\n}\nbb_join: {\n}`, [2, 4, 6])),
      },
      {
        title: "Close bb0 with a branch",
        note: "<code>lower_condition</code> evaluates the condition and ends the current block with a <code>branch</code> terminator. <code>[bb_then, bb_else]</code> means: go to the first if true, the second if false. <code>bb0</code> is now closed. A closed block cannot take more statements.",
        html: split(COLS, "lower_if", pre(LOWER_IF, [6]), "MIR so far", pre(`bb0: {\n  branch copy _1 -> [bb_then, bb_else];\n}\nbb_then: {\n}\nbb_else: {\n}\nbb_join: {\n}`, [1])),
      },
      {
        title: "Fill the then block",
        note: "The current block is switched to <code>bb_then</code> and the branch body is lowered into it, with the same <code>dest</code>. Then the block is closed with <code>goto</code> to the join block.",
        html: split(COLS, "lower_if", pre(LOWER_IF, [8, 9, 10]), "MIR so far", pre(`bb0: {\n  branch copy _1 -> [bb_then, bb_else];\n}\nbb_then: {\n  _2 = const 1_i64;\n  goto -> bb_join;\n}\nbb_else: {\n}\nbb_join: {\n}`, [4, 5])),
      },
      {
        title: "Fill the else block",
        note: "Same for the other arm. Both arms write the same local, <code>_2</code>. That is allowed because MIR locals can be assigned more than once. If the source has no <code>else</code>, the real code assigns <code>null</code> to <code>dest</code> here.",
        html: split(COLS, "lower_if", pre(LOWER_IF, [12, 13, 14]), "MIR so far", pre(`bb0: {\n  branch copy _1 -> [bb_then, bb_else];\n}\nbb_then: {\n  _2 = const 1_i64;\n  goto -> bb_join;\n}\nbb_else: {\n  _2 = const 2_i64;\n  goto -> bb_join;\n}\nbb_join: {\n}`, [8, 9])),
      },
      {
        title: "Continue in the join block",
        note: "<code>bb_join</code> becomes the current block and <code>lower_if</code> returns. Whatever comes after the <code>if</code> in the source is appended there. Here that is the tail expression <code>x</code>, which copies <code>_2</code> into the return slot <code>_0</code>. The nesting is gone: four flat blocks and three kinds of jump.",
        html: split(COLS, "lower_if", pre(LOWER_IF, [16]), "Finished", pre(`bb0: {\n  branch copy _1 -> [bb_then, bb_else];\n}\nbb_then: {\n  _2 = const 1_i64;\n  goto -> bb_join;\n}\nbb_else: {\n  _2 = const 2_i64;\n  goto -> bb_join;\n}\nbb_join: {\n  _0 = copy _2;\n  return;\n}`, [11, 12, 13])),
      },
    ],
  },

  "lower-while": {
    title: "Lowering a while loop into blocks (Rust abridged from the AstStmt::While arm in lower.rs)",
    frames: [
      {
        title: "The input",
        note: "This is <code>simple_while_loop</code> from the test corpus. <code>i</code> is local <code>_1</code>. The current block is <code>bb0</code> and already holds <code>_1 = const 0_i64</code>.",
        html: split(COLS, "BAML", pre(`let i = 0;\nwhile (i < 10) {\n  i = i + 1;\n};\nreturn i;`, [1]), "MIR so far", pre(`bb0: {\n  _1 = const 0_i64;\n}`, [])),
      },
      {
        title: "Three blocks: test, body, exit",
        note: "A loop needs a block for the test because the test runs many times, and a block must be entered from the top. So the test cannot stay inside <code>bb0</code>. <code>bb0</code> is closed with a <code>goto</code> into it.",
        html: split(COLS, "lower_stmt", pre(LOWER_WHILE, [1, 2, 3, 5]), "MIR so far", pre(`bb0: {\n  _1 = const 0_i64;\n  goto -> bb_cond;\n}\nbb_cond: {\n}\nbb_body: {\n}\nbb_exit: {\n}`, [2, 4, 6, 8])),
      },
      {
        title: "The test block ends in a branch",
        note: "True goes to the body, false goes to the exit. This block is called the loop <b>header</b>.",
        html: split(COLS, "lower_stmt", pre(LOWER_WHILE, [7, 8]), "MIR so far", pre(`bb0: {\n  _1 = const 0_i64;\n  goto -> bb_cond;\n}\nbb_cond: {\n  _3 = copy _1;\n  _2 = int_lt copy _3, const 10_i64;\n  branch copy _2 -> [bb_body, bb_exit];\n}\nbb_body: {\n}\nbb_exit: {\n}`, [5, 6, 7])),
      },
      {
        title: "The body ends by jumping back",
        note: "After the body, <code>goto -> bb_cond</code>. This edge points from a later block to an earlier one. It is called a <b>back edge</b>, and it is the only thing that makes this a loop. There is no loop construct in MIR.",
        html: split(COLS, "lower_stmt", pre(LOWER_WHILE, [10, 11, 12]), "MIR so far", pre(`bb0: {\n  _1 = const 0_i64;\n  goto -> bb_cond;\n}\nbb_cond: {\n  _3 = copy _1;\n  _2 = int_lt copy _3, const 10_i64;\n  branch copy _2 -> [bb_body, bb_exit];\n}\nbb_body: {\n  _4 = copy _1;\n  _1 = int_add copy _4, const 1_i64;\n  goto -> bb_cond;      // back edge\n}\nbb_exit: {\n}`, [10, 11, 12])),
      },
      {
        title: "Code after the loop goes in the exit block",
        note: "<code>bb_exit</code> becomes the current block. <code>return i</code> is lowered into it. <code>break</code> inside the body would be a <code>goto -> bb_exit</code>, and <code>continue</code> a <code>goto -> bb_cond</code>: the lowering keeps both targets in a <code>LoopContext</code> while it is inside the loop.",
        html: split(COLS, "lower_stmt", pre(LOWER_WHILE, [14]), "Finished (before optimisation)", pre(`bb0: {\n  _1 = const 0_i64;\n  goto -> bb_cond;\n}\nbb_cond: {\n  _3 = copy _1;\n  _2 = int_lt copy _3, const 10_i64;\n  branch copy _2 -> [bb_body, bb_exit];\n}\nbb_body: {\n  _4 = copy _1;\n  _1 = int_add copy _4, const 1_i64;\n  goto -> bb_cond;\n}\nbb_exit: {\n  _0 = copy _1;\n  return;\n}`, [14, 15, 16])),
      },
    ],
  },

  "call-unwind": {
    title: "One call, two ways out (MIR simplified, written in the printer's syntax)",
    frames: [
      {
        title: "The code",
        note: "<code>risky</code> may throw. The <code>catch</code> turns any error into the string <code>\"caught\"</code>. The call is the last thing in <code>bb0</code> because it is a <b>terminator</b>: it names the block to continue in.",
        html: stack("BAML", pre(CALL_SRC, [1]), "MIR", pre(CALL_MIR, [1])),
      },
      {
        title: "Path 1: risky returns",
        note: "The result is written to the call's destination, here the return slot <code>_0</code>. Control continues at the first block in the brackets, the <b>target</b>: <code>bb1</code>.",
        html: stack("What happened", kv({ "risky(x)": "returned \"ok\"", "_0": "\"ok\"", "next block": "bb1 (target)" }, "next block"), "MIR", pre(CALL_MIR, [1, 5])),
      },
      {
        title: "Path 2: risky throws",
        note: "No result is written. Control continues at the <b>unwind</b> block, <code>bb2</code>. To unwind means to leave the callee's frames early because of an error, instead of returning through them normally.",
        html: stack("What happened", kv({ "risky(x)": "threw \"string error\"", "_0": "not written", "next block": "bb2 (unwind)" }, "next block"), "MIR", pre(CALL_MIR, [1, 8])),
      },
      {
        title: "The handler block receives the error",
        note: "<code>[landing _2, _3]</code> says what arrives with the jump: the error value is placed in <code>_2</code> and its <code>baml.errors.Context</code> in <code>_3</code> before the first statement of <code>bb2</code> runs. The handler then writes its own result and rejoins the normal path.",
        html: stack("Locals in bb2", kv({ "_2 (e)": "\"string error\"", "_3": "baml.errors.Context", "_0": "\"caught\"" }, "_0"), "MIR", pre(CALL_MIR, [8, 9, 10])),
      },
      {
        title: "The same handler covers the whole block",
        note: "<code>bb0 [unwind bb2]</code> is a property of the block, not only of the call. A throw or a panic raised by any statement in <code>bb0</code> lands in <code>bb2</code>. The lowering code sets this on every block it creates while it is inside the <code>catch</code>.",
        html: stack("crates/baml_bcu/src/mir/mod.rs", pre(`pub struct BasicBlock {\n    pub id: BlockId,\n    pub statements: Vec<Statement>,\n    pub terminator: Option<Terminator>,\n    ...\n    /// Handler a throw or panic raised anywhere\n    /// in this block unwinds to.\n    pub unwind: Option<BlockId>,\n    /// Set on a handler block: what the VM lands here with.\n    pub landing: Option<Landing>,\n    ...\n}`, [7, 9]), "MIR", pre(CALL_MIR, [0, 8])),
      },
    ],
  },

  fixpoint: {
    title: "The cleanup loop reaching a fixed point (hand-worked trace; pass order from optimize_body)",
    frames: [
      {
        title: "Straight out of lowering",
        note: "Lowering translates each source construct by itself, so the result is correct and wasteful. The loop in <code>optimize_body</code> measures the body as three numbers before each round: blocks, locals, statements.",
        html: split("0.8fr 1.2fr", "BAML", pre(FIX_SRC, []), "MIR  size = (3 blocks, 6 locals, 6 statements)", pre(FIX_0, [])),
      },
      {
        title: "Round 1: constant folding rewrites the branch",
        note: "<code>fold_constants</code> sees that <code>_2</code> is assigned once, with a constant. It replaces the reads of <code>_2</code> with <code>false</code>. Now the branch tests a constant, so it becomes a plain <code>goto</code> to the false side.",
        html: split("0.8fr 1.2fr", "Pass that ran", kv({ "eliminate_dead_blocks": "nothing to do", "merge_passthrough_blocks": "nothing to do", "fold_constants": "branch -> goto" }, "fold_constants"), "MIR", pre(FIX_1, [3, 4])),
      },
      {
        title: "Round 1: the block nobody jumps to is removed",
        note: "<code>eliminate_dead_blocks</code> walks the graph from <code>bb0</code> and keeps what it can reach. <code>bb1</code> is not reachable any more. Folding did not delete it. Folding only changed one terminator, and a different pass picked up the consequence.",
        html: split("0.8fr 1.2fr", "Pass that ran", kv({ "fold_constants": "done", "eliminate_dead_blocks": "removed bb1" }, "eliminate_dead_blocks"), "MIR  size = (2, 6, 4)", pre(FIX_2, [1, 3])),
      },
      {
        title: "Round 1: writes that nobody reads are removed",
        note: "<code>eliminate_dead_stores</code> removes the two assignments whose values are never read. <code>eliminate_dead_locals</code> then deletes the locals that have no mentions left and renumbers the rest.",
        html: split("0.8fr 1.2fr", "Pass that ran", kv({ "eliminate_dead_stores": "removed 2 writes", "propagate_copies": "next", "eliminate_dead_locals": "removed _2, _4, _5" }, "eliminate_dead_stores"), "MIR", pre(FIX_3, [])),
      },
      {
        title: "End of round 1: compare the size",
        note: "The loop compares the three numbers from before the round with the numbers now. They differ, so some pass did something, and that may have created work for another pass. The loop runs again.",
        html: split("0.8fr 1.2fr", "Size before and after round 1", kv({ before: "(3, 6, 6)", after: "(2, 3, 2)", "changed?": "yes: go again" }, "changed?"), "MIR", pre(FIX_3, [])),
      },
      {
        title: "Round 2: nothing changes",
        note: "Every pass runs again and finds nothing. The size is the same before and after, so the loop stops. A state that a process maps to itself is called a <b>fixed point</b>. The real passes may tidy this body further than the trace shows. What the trace shows is the stopping rule.",
        html: split("0.8fr 1.2fr", "Size before and after round 2", kv({ before: "(2, 3, 2)", after: "(2, 3, 2)", "changed?": "no: stop" }, "changed?"), "crates/baml_compiler2_mir/src/optimize.rs", pre(`loop {\n    let before = size(body);\n    eliminate_dead_blocks(body);\n    ...\n    merge_passthrough_blocks(body);\n    if before == size(body) {\n        break;\n    }\n}`, [5, 6])),
      },
    ],
  },

  inline: {
    title: "Inlining one call (bodies simplified, in the printer's syntax)",
    frames: [
      {
        title: "Two functions and one call",
        note: "<b>Inlining</b> means replacing a call with a copy of the callee's body. The callee is the function being called. Here <code>main</code> calls <code>double</code>.",
        html: split("1fr 1fr", "BAML", pre(INL_SRC, [3]), "Callee MIR", pre(INL_CALLEE, [])),
      },
      {
        title: "Is the callee eligible?",
        note: "The inliner counts statements plus terminators. <code>double</code> has 1 statement and 1 terminator: size 2, far below <code>MAX_CALLEE_SIZE = 24</code>. It also has no handler blocks, no logging intrinsics, no closures and no trace hook. Each of those makes a function keep its own frame.",
        html: split("1fr 1.15fr", "Checks (inline.rs)", kv({ "size <= 24": "2: yes", "traced / LLM function": "no", "has handler or defer blocks": "no", "has lambdas or captured locals": "no", "depth <= 4": "1: yes", "caller growth <= 400": "2: yes" }, "size <= 24"), "Caller MIR before", pre(INL_CALLER_0, [2])),
      },
      {
        title: "Splice the callee's blocks into the caller",
        note: "The call terminator becomes a <code>goto</code> into a copy of the callee's blocks. The callee's locals are renumbered so they do not collide with the caller's. Its parameter receives the argument. The value it would have returned is computed into the call's destination, <code>_2</code>. Its <code>return</code> becomes a <code>goto</code> to the call's target block.",
        html: split("1fr 1fr", "Caller MIR before", pre(INL_CALLER_0, [2]), "Caller MIR after the splice", pre(INL_CALLER_1, [2, 3, 5, 6, 7])),
      },
      {
        title: "The copied block remembers where it came from",
        note: "<code>[inlined user.double]</code> is real printer output. Each copied block carries an <code>InlineScopeId</code>. If an error is raised inside it, the stack trace still shows a frame for <code>double</code>, even though no call happened at run time.",
        html: stack("crates/baml_bcu/src/mir/mod.rs", pre(`pub struct BasicBlock {\n    ...\n    /// Set on a block copied by the inliner: index into\n    /// MirFunction::inline_scopes. None for the\n    /// function's own code.\n    pub inline: Option<InlineScopeId>,\n}`, [5]), "Caller MIR", pre(INL_CALLER_1, [5])),
      },
      {
        title: "Run the cleanup loop again",
        note: "After a splice the cleanup passes run on the caller once more. Copy propagation removes <code>_3</code>. The cost of the call (a new frame, passing the argument, jumping out and back) is gone, and the multiply and the add are now in one function where later passes can see both. The real snapshots on this page have the same shape: an entry block that jumps into a tagged block.",
        html: split("1fr 1fr", "After the splice", pre(INL_CALLER_1, []), "After cleanup", pre(INL_CALLER_2, [5, 9])),
      },
    ],
  },

  rotate: {
    title: "Loop rotation on simple_while_loop (right column is the real snapshot)",
    frames: [
      {
        title: "The loop as lowering produced it",
        note: "Each trip around the loop executes two jumps: the conditional branch at the end of <code>bb1</code> and the unconditional <code>goto -> bb1</code> at the end of <code>bb2</code>.",
        html: split("1fr 1fr", "Before rotation (reconstructed)", pre(ROT_BEFORE, [7, 12]), "Jumps per iteration", kv({ "bb1: branch": "1", "bb2: goto -> bb1": "1", total: "2" }, "total")),
      },
      {
        title: "Copy the test to the bottom",
        note: "<code>rotate_loops</code> copies the header's test into a new block, <code>bb3</code>, and sends the back edge there. The copy branches directly back to the body. The copy gets fresh temporaries <code>_5</code> and <code>_6</code>.",
        html: split("1fr 1fr", "Before", pre(ROT_BEFORE, [4, 5, 6, 7]), "After: mir.snap for simple_while_loop", pre(ROT_AFTER, [14, 15, 16, 17])),
      },
      {
        title: "One jump per iteration",
        note: "Inside the loop, control now goes <code>bb2 -> bb3 -> bb2</code>. The <code>goto -> bb3</code> costs nothing in machine code when <code>bb3</code> is placed directly after <code>bb2</code>, because execution falls through to the next instruction. That leaves one conditional jump per trip.",
        html: split("1fr 1fr", "After", pre(ROT_AFTER, [12, 17]), "Jumps per iteration", kv({ "bb2: goto -> bb3": "0 (falls through)", "bb3: branch": "1", total: "1" }, "total")),
      },
      {
        title: "The original test still runs once",
        note: "<code>bb1</code> is kept and runs on entry. If the condition is false the first time, the body never runs. A loop that runs zero times before rotation still runs zero times after.",
        html: split("1fr 1fr", "After", pre(ROT_AFTER, [4, 5, 6, 7]), "Why this is safe (loops.rs)", `<p style="margin:0;font-size:14px">"This is tail duplication and nothing else: on every path the program runs the same statements in the same order under the same handler, so no trap, effect, or heap read moves."</p>`),
      },
    ],
  },

  scalar: {
    title: "Scalar replacement dissolving one object (MIR hand-written in the printer's syntax)",
    frames: [
      {
        title: "A temporary object",
        note: "<code>p</code> is created, read four times, and never used again. The first MIR line is an <b>aggregate</b>: an rvalue that allocates a class instance on the heap and fills its fields in declaration order. Fields print as slot numbers, so <code>_3.0</code> is <code>p.x</code>.",
        html: split("0.8fr 1.2fr", "BAML", pre(SR_SRC, [6, 7]), "MIR before", pre(SR_0, [0])),
      },
      {
        title: "List every mention of _3",
        note: "The pass collects every place the local appears and sorts each mention into allowed or not. All five are on the allow-list: one definition by a class aggregate, four field reads.",
        html: split("1fr 1fr", "Mentions of _3", kv({ "_3 = user.Point { .. }": "definition by aggregate: ok", "copy _3.0": "field read: ok", "copy _3.0 ": "field read: ok", "copy _3.1": "field read: ok", "copy _3.1 ": "field read: ok", verdict: "does not escape" }, "verdict"), "MIR before", pre(SR_0, [0, 1, 2, 4, 5])),
      },
      {
        title: "One local per field",
        note: "The pass declares a new local for each slot of the class. The aggregate becomes one assignment per field, written at the point where the allocation was. Every <code>_3.0</code> becomes <code>_10</code> and every <code>_3.1</code> becomes <code>_11</code>.",
        html: split("1fr 1fr", "MIR before", pre(SR_0, [0, 1, 2, 4, 5]), "MIR after scalar_replace::run", pre(SR_1, [0, 1, 2, 3, 5, 6])),
      },
      {
        title: "The heap never hears about it",
        note: "There is no allocation, no object header, nothing for the collector to trace, and no atomic field access. A <b>scalar</b> is a single value such as an integer, as opposed to an object with parts. The object was replaced by scalars.",
        html: mem([{ name: "norm2 (before)", slots: { a: "3", b: "4", p: "#P" } }, { name: "norm2 (after)", slots: { a: "3", b: "4", "p.x": "3", "p.y": "4" }, on: true }], [{ id: "#P", body: "Point { x: 3, y: 4 }  (only in the before version)", tone: "dead" }]),
      },
      {
        title: "The cleanup loop finishes the job",
        note: "Scalar replacement runs inside the cleanup loop, so copy propagation and dead-local elimination run right after it in the same round. The field locals are copies of the parameters and disappear. Two multiplies and one add remain.",
        html: split("1fr 1fr", "After scalar replacement", pre(SR_1, []), "After the rest of the round", pre(SR_2, [])),
      },
    ],
  },

  "points-to": {
    title: "Thread-escape analysis on four statements (simplified model of escape.rs)",
    frames: [
      {
        title: "The question",
        note: "For each object: can a task on another thread ever hold a reference to it? If not, its fields can be read and written with plain instructions. <b>Points-to analysis</b> answers by tracking, for every local, which objects it may refer to.",
        html: two("BAML (illustrative)", pre(`let a = Counter { n: 0 };\nlet b = a;\nlet c = Counter { n: 0 };\nregistry.add(c);\na.n = a.n + 1;`, []), "Nodes", qrow([node("a", "ok", "?"), node("b", "ok", "?"), node("c", "ok", "?")])),
      },
      {
        title: "An allocation the analysis saw starts as thread-local",
        note: "The analysis keeps one abstract <b>node</b> per local. A node whose value came from an allocation in this function starts out not shared. Globals and call results start out shared, because the analysis did not see where they came from. A parameter is shared unless the caller proves otherwise: the real analysis records \"thread-local if the caller's argument is\" as a bit mask per parameter.",
        html: two("Statement", pre(`let a = Counter { n: 0 };\nlet b = a;\nlet c = Counter { n: 0 };\nregistry.add(c);\na.n = a.n + 1;`, [0, 2]), "Nodes", qrow([node("a", "same", "allocated here: thread-local"), node("b", "ok", "?"), node("c", "same", "allocated here: thread-local")])),
      },
      {
        title: "A copy merges two nodes",
        note: "<code>let b = a</code> means both locals may refer to the same object. The analysis merges their nodes into one and never separates them again. This is the Steensgaard style: it is imprecise, and it takes time proportional to the size of the function.",
        html: two("Statement", pre(`let a = Counter { n: 0 };\nlet b = a;\nlet c = Counter { n: 0 };\nregistry.add(c);\na.n = a.n + 1;`, [1]), "Nodes", qrow([node("a, b", "same", "one node: thread-local"), node("c", "same", "thread-local")])),
      },
      {
        title: "Passing a reference to code the analysis cannot see into",
        note: "<code>c</code> is handed to a call. Unless the analysis has a summary of the callee that says otherwise, the callee could store the reference anywhere, including somewhere another task reads. The node becomes <b>shared</b>, and so does everything reachable through its fields.",
        html: two("Statement", pre(`let a = Counter { n: 0 };\nlet b = a;\nlet c = Counter { n: 0 };\nregistry.add(c);\na.n = a.n + 1;`, [3]), "Nodes", qrow([node("a, b", "same", "thread-local"), node("c", "new", "shared: passed to a call")])),
      },
      {
        title: "The backend reads the verdict per access",
        note: "At <code>a.n = a.n + 1</code> the backend asks <code>object_is_thread_local(a)</code>. The answer is yes, so it emits a plain load and a plain store. An access through <code>c</code> would get the synchronised version. A wrong \"shared\" costs time. A wrong \"thread-local\" would be a data race, so every case the analysis does not model counts as shared.",
        html: two("Statement", pre(`let a = Counter { n: 0 };\nlet b = a;\nlet c = Counter { n: 0 };\nregistry.add(c);\na.n = a.n + 1;`, [4]), "Field access chosen", kv({ "a.n": "plain load / store", "b.n": "plain load / store", "c.n": "atomic load / store" }, "a.n")),
      },
    ],
  },
};
