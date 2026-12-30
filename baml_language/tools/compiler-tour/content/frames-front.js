// Step-through frames for the orientation and front-end pages. Each entry: { title, frames: [{ title, note, html }] }.
import { esc } from "../js/h.js";
import { pre, two, kv, mem, gens, qrow } from "./kit.js";

// A line of source with the part already consumed dimmed and the current token outlined.
const scan = (text, from, to) =>
  `<pre style="font:14px/1.6 var(--mono);margin:0 0 4px;white-space:pre-wrap"><span style="opacity:.4">${esc(text.slice(0, from))}</span><span style="background:var(--accent-bg);outline:1px solid var(--accent);border-radius:3px">${esc(text.slice(from, to))}</span>${esc(text.slice(to))}</pre>`;
// Token chips: [text, kind name, colour class].
const chips = (list) =>
  `<div class="chips">${list.map(([t, k, c]) => `<span class="chip ${c || ""}">${esc(t)}<small>${esc(k)}</small></span>`).join("")}</div>`;
const lexFrame = (text, from, to, list) => scan(text, from, to) + chips(list);
// Layout helpers: the frame area is about 690px wide, so long code lines need an uneven split or a stack.
const small = (html) => html.replaceAll('<ol class="lines"', '<ol class="lines" style="font-size:12px"');
const split = (cols, lt, l, rt, r) =>
  `<div class="split" style="grid-template-columns:${cols}"><div class="panel"><h6>${lt}</h6>${small(l)}</div><div class="panel"><h6>${rt}</h6>${small(r)}</div></div>`;
const stack = (tt, t, bt, b) => `<div class="panel" style="margin-bottom:10px"><h6>${tt}</h6>${t}</div><div class="panel"><h6>${bt}</h6>${b}</div>`;
const one = (title, html) => `<div class="panel"><h6>${title}</h6>${html}</div>`;
const para = (html) => `<p style="margin:0;font-size:14px">${html}</p>`;

const LEX = "let n = 42; // hi";
const T_LET = ["let", "Let", "op"];
const T_WS = ["␣", "Whitespace", ""];
const T_N = ["n", "Word", "id"];
const T_EQ = ["=", "Equals", "op"];
const T_42 = ["42", "Integer", "num"];
const T_SEMI = [";", "Semicolon", "op"];
const T_COM = ["// hi", "LineComment", ""];

// Abridged from expr_bp and infix in crates/baml_parser/src/expr.rs.
const PRATT = `
fn expr_bp(p, min_bp) -> AnyExpr {
  let lhs = prefix(p)?;        // one operand
  infix(p, lhs, min_bp)
}
fn infix(p, mut lhs, min_bp) -> AnyExpr {
  loop {
    let (left_bp, right_bp) =
        BinaryOp::at(..)?.binding_power();
    if left_bp < min_bp {
      break;                   // too weak: not ours
    }
    let op = p.cur.eat_op::<BinaryOp>();
    let rhs = expr_bp(p, right_bp);
    lhs = AnyExpr::Binary(p.alloc(mark,
              BinaryExpr { lhs, op, rhs }));
  }
  lhs
}`;
const BP = { "+  -": "(22, 23)", "*  /  %": "(24, 25)" };

const BROKEN = `function (x) -> {
class {
enum E { A int | string }`;

const SCOPE_SRC = `const base = 10;

function scale(n: int) -> int {
    let factor = 3;
    if (n > 0) {
        let bonus = 1;
        n * factor + bonus + base
    } else {
        0
    }
}`;

const LLM_SRC = `function QuotedPrompt(topic: string) -> string {
  client: QuotedPromptClient
  prompt: "Write one sentence. ..."
}`;

const stage = (rows, active) => qrow(rows.map(([name, why], i) => [name, i < active ? "same" : i === active ? "new" : "stale", why]));
const BUILD = [
  ["1. front end", "every .baml file: text -> tree -> names -> types"],
  ["2. MIR lowering", "one BcuModule per package"],
  ["3. MIR linker", "all packages -> one LinkedMirProgram, optimised again"],
  ["4. Cranelift", "linked MIR -> machine code in an object file"],
  ["5. system linker", "object file + runtime library -> ./main"],
];

const BYTECODE = `
function chained_and(a, b, c) {
    load_var a
    pop_jump_if_true L0
    load_const false
    jump L1

  L0:
    load_var b

  L1:
    pop_jump_if_true L2
    load_const false
    jump L3

  L2:
    load_var c

  L3:
    return
}`;

const VM_LOOP = `
// simplified interpreter loop, not the bex_vm source
loop {
  let instr = code[pc];   // fetch
  pc += 1;
  match instr {           // decode + dispatch
    LoadVar(i)       => stack.push(locals[i]),
    LoadConst(k)     => stack.push(consts[k]),
    PopJumpIfTrue(t) => if stack.pop() { pc = t },
    Jump(t)          => pc = t,
    Return           => return stack.pop(),
  }
}`;

const NATIVE = `
; illustrative arm64, not real compiler output
chained_and:
    cbz  w0, .false     ; a == 0 ? jump
    cbz  w1, .false     ; b == 0 ? jump
    mov  w0, w2         ; result = c
    ret
.false:
    mov  w0, #0
    ret`;

const FACT = `function fact(n: int) -> int {
    if (n <= 1) { 1 } else { n * fact(n - 1) }
}

function main() -> int {
    fact(3)
}`;

export const FRAMES_FRONT = {
  // ------------------------------------------------------------------------------- orientation
  journey: {
    title: "From `baml pack --native main` to a running process",
    frames: [
      {
        title: "You type: baml pack --native main",
        note: "The <code>baml</code> program on your machine is the compiler. It loads every <code>.baml</code> file of the project into an in-memory database and starts the five stages below. Nothing has been written to disk yet.",
        html: stage(BUILD, -1),
      },
      {
        title: "Stage 1: understand the source",
        note: "Each file is turned into a tree, each name is matched to its declaration, and each expression gets a type. If your program has an error, the build stops here with a message that points at the source text. Everything after this stage assumes the program is valid.",
        html: stage(BUILD, 0),
      },
      {
        title: "Stage 2: rewrite each function as MIR",
        note: "MIR is a flat form of the program: numbered variables, simple statements, and jumps. Each package (your code, each dependency, the standard library) becomes one <code>BcuModule</code>. This is the last form that does not depend on the CPU.",
        html: stage(BUILD, 1),
      },
      {
        title: "Stage 3: join the packages",
        note: "The MIR linker merges all modules into one program and replaces every cross-package name with a direct reference. Then it optimises again, because now a function from one package can be copied into a caller from another.",
        html: stage(BUILD, 2),
      },
      {
        title: "Stage 4: generate machine code",
        note: "Cranelift translates every MIR function into instructions for your CPU and writes them into an object file. The object file still has holes where it calls runtime functions such as the allocator, because those live in a different file.",
        html: stage(BUILD, 3),
      },
      {
        title: "Stage 5: link",
        note: "The system linker copies your object file and the prebuilt runtime library into one executable and fills the holes with real addresses. The compiler's work is done. The file <code>./main</code> contains no BAML source, no MIR and no compiler.",
        html: stage(BUILD, 4),
      },
      {
        title: "Later, you type: ./main",
        note: "The operating system maps the file into memory and jumps to its start code, which calls the generated <code>main</code>. That calls the runtime's <code>baml_rt_main</code> with pointers to the tables the compiler generated. The runtime starts its worker threads and calls your BAML function. From here on the CPU executes your function's instructions directly.",
        html: two("At build time (once)", qrow(BUILD.map(([n, w]) => [n, "same", "done"])), "At run time (every start)", qrow([["OS loads ./main", "new", "maps the file into memory"], ["main", "new", "generated code"], ["baml_rt_main", "new", "runtime: start workers, heap"], ["your function", "new", "machine code, runs directly"]])),
      },
    ],
  },

  "one-line": {
    title: "One expression in every representation (each form simplified to this one line)",
    frames: [
      {
        title: "Text",
        note: "What you wrote, inside <code>function f(a: int, b: int) -> int</code>. To the compiler this is 9 characters. It has no structure yet.",
        html: one("BAML", pre(`a + b * 2`, [0])),
      },
      {
        title: "Tokens",
        note: "The lexer groups characters into tokens and labels each with a kind. Spaces are tokens too. The kind names are the real ones from <code>baml_syntax</code>.",
        html: chips([["a", "Word", "id"], T_WS, ["+", "Plus", "op"], T_WS, ["b", "Word", "id"], T_WS, ["*", "Star", "op"], T_WS, ["2", "Integer", "num"]]),
      },
      {
        title: "Syntax tree",
        note: "The parser nests the tokens. <code>*</code> binds tighter than <code>+</code>, so the multiplication sits deeper. The tree still knows the position of every token.",
        html: one("Tree (simplified)", pre(`BinaryExpr\n  lhs: Name "a"\n  op:  +\n  rhs: BinaryExpr\n         lhs: Name "b"\n         op:  *\n         rhs: Literal 2`, [0, 3])),
      },
      {
        title: "Names and types",
        note: "The front end finds what <code>a</code> and <code>b</code> refer to (the two parameters) and gives every node a type. Both operands of each operator are <code>int</code>, so both results are <code>int</code>.",
        html: two("Names", kv({ a: "parameter 0 of f", b: "parameter 1 of f" }), "Types", kv({ a: "int", b: "int", "2": "int", "b * 2": "int", "a + b * 2": "int" }, "a + b * 2")),
      },
      {
        title: "MIR",
        note: "The tree is flattened. Each operation becomes one statement that writes a numbered local. Because the types are known, the operations are the integer versions: <code>int_mul</code>, <code>int_add</code>. <code>_0</code> is the slot for the return value.",
        html: one("MIR", pre(`_3 = int_mul copy _2, const 2_i64;\n_0 = int_add copy _1, copy _3;\nreturn;`, [0, 1])),
      },
      {
        title: "Cranelift IR",
        note: "Cranelift's own representation. Each value (<code>v0</code>, <code>v1</code>, ...) is assigned exactly once, and types are machine types: <code>i64</code> is a 64-bit integer. The opcodes <code>iconst</code>, <code>imul</code>, <code>iadd</code> are real Cranelift instructions. The listing leaves out everything the backend adds around them.",
        html: one("Cranelift IR (simplified)", pre(`v2 = iconst.i64 2\nv3 = imul v1, v2\nv4 = iadd v0, v3\nreturn v4`, [1, 2])),
      },
      {
        title: "Machine code",
        note: "Two instructions on arm64. <code>x0</code> and <code>x1</code> are CPU registers that hold <code>a</code> and <code>b</code>. This listing is illustrative. The point is the size of the result: the whole expression is a few bytes that the CPU executes with no further interpretation.",
        html: one("arm64 (illustrative)", pre(`lsl  x8, x1, #1     ; x8 = b * 2  (shift left by one bit)\nadd  x0, x0, x8     ; x0 = a + x8\nret`, [0, 1])),
      },
    ],
  },

  dispatch: {
    title: "The same function run by an interpreter and as native code",
    frames: [
      {
        title: "The function",
        note: "<code>chained_and</code> from the test corpus. It returns <code>a &amp;&amp; b &amp;&amp; c</code>. We run it with <code>a = true, b = false</code>.",
        html: one("BAML", pre(`function chained_and(a: bool, b: bool, c: bool) -> bool {\n    let ok = a && b && c;\n    ok\n}`, [1])),
      },
      {
        title: "What the VM path ships: bytecode",
        note: "This is the real bytecode snapshot for the function. Bytecode is a list of small instructions for an imaginary machine. The real CPU cannot execute it. A program has to read it and act on it.",
        html: split("1fr 1fr", "bytecode.snap (signature shortened)", pre(BYTECODE, []), "Who executes it", para("An <b>interpreter</b>: a loop, written in Rust and compiled into the host binary, that reads one instruction at a time.")),
      },
      {
        title: "Interpreter: fetch, decode, act",
        note: "For <code>load_var a</code> the loop reads the instruction from memory, increments its position counter, jumps to the matching arm, and pushes a value onto its operand stack. That is several real CPU instructions and a hard-to-predict jump, spent on moving a value that was already in memory.",
        html: split("0.75fr 1.25fr", "Bytecode", pre(BYTECODE, [1]), "Interpreter (simplified)", pre(VM_LOOP, [2, 3, 4, 5])),
      },
      {
        title: "Interpreter: every instruction pays again",
        note: "<code>pop_jump_if_true L0</code>: fetch, decode, pop, test, set the position. Then <code>load_var b</code>, then <code>pop_jump_if_true L2</code>, then <code>load_const false</code>, <code>jump L3</code>, <code>return</code>. Seven trips around the loop. The decode cost is paid on every trip, and it is paid again the next time the function is called.",
        html: split("0.75fr 1.25fr", "Bytecode", pre(BYTECODE, [2, 7, 10, 11, 12, 18]), "Interpreter (simplified)", pre(VM_LOOP, [4, 7])),
      },
      {
        title: "AOT: the decode was done at build time",
        note: "The native path translates the function into CPU instructions once, on the build machine. At run time there is no loop and no operand stack. With <code>a = true, b = false</code> the CPU executes four instructions: two tests, one move, one return.",
        html: split("1.2fr 0.8fr", "Native code (illustrative)", pre(NATIVE, [2, 3, 7, 8]), "What ran", kv({ "interpreter trips": "0", "CPU instructions": "4", "compiler present at run time": "no" }, "CPU instructions")),
      },
      {
        title: "JIT: start as an interpreter, compile what turns out to be hot",
        note: "A <b>JIT</b> (just-in-time compiler) ships the interpreter and a compiler together. It interprets at first, counts how often each function runs, and compiles the busy ones to machine code while the program is running. BAML does not have this mode. It is here because V8 and the JVM work this way, and because it explains what <code>--native</code> gives up: a JIT can use what it observed at run time.",
        html: qrow([["Interpreter", "ok", "ships: bytecode + loop.  compile cost at run time: none.  speed: slow"], ["JIT", "ok", "ships: bytecode + loop + compiler.  compile cost: while running.  speed: fast after warm-up"], ["AOT", "same", "ships: machine code + runtime.  compile cost: at build.  speed: fast from the first call"]]),
      },
    ],
  },

  recursion: {
    title: "The stack growing and shrinking during fact(3)",
    frames: [
      {
        title: "The code",
        note: "<code>fact</code> calls itself. Every call that has started and not yet returned needs its own copy of <code>n</code>. Watch where those copies live.",
        html: one("BAML", pre(FACT, [1, 5])),
      },
      {
        title: "main calls fact(3)",
        note: "A frame for <code>fact</code> is pushed. A <b>frame</b> is the block of stack memory that belongs to one call. It holds the call's locals and the <b>return address</b>: the position in the caller's code to continue at when this call ends.",
        html: mem([{ name: "main", slots: { "return address": "(runtime)" } }, { name: "fact  n=3", slots: { n: "3", "return address": "in main" }, on: true }], []),
      },
      {
        title: "fact(3) calls fact(2), which calls fact(1)",
        note: "Each call pushes one more frame. The three values of <code>n</code> exist at the same time, each in its own frame. No allocation happened: pushing a frame is one subtraction on the <b>stack pointer</b>, the register that holds the address of the newest frame.",
        html: mem([{ name: "main", slots: { "return address": "(runtime)" } }, { name: "fact  n=3", slots: { n: "3", "return address": "in main" } }, { name: "fact  n=2", slots: { n: "2", "return address": "in fact" } }, { name: "fact  n=1", slots: { n: "1", "return address": "in fact" }, on: true }], []),
      },
      {
        title: "fact(1) returns 1",
        note: "The newest frame is dropped by adding its size back to the stack pointer. The result travels in a register. The bytes of the dropped frame are still there, but nothing refers to them and the next call will overwrite them.",
        html: mem([{ name: "main", slots: { "return address": "(runtime)" } }, { name: "fact  n=3", slots: { n: "3", "return address": "in main" } }, { name: "fact  n=2", slots: { n: "2", "result so far": "2 * 1" }, on: true }, { name: "fact  n=1", slots: { n: "1" }, gone: true }], []),
      },
      {
        title: "The calls return in the reverse order",
        note: "The call that started last finishes first. That is why one moving edge is enough to manage all of this memory, and why it is called a stack.",
        html: mem([{ name: "main", slots: { result: "6" }, on: true }, { name: "fact  n=3", slots: { n: "3" }, gone: true }, { name: "fact  n=2", slots: { n: "2" }, gone: true }], []),
      },
      {
        title: "What if it were fact(1000000)?",
        note: "A million frames do not fit. A BAML task's stack is 256 KiB. Generated code compares the stack position with a limit when a function starts, and raises an error you can catch when the limit is passed. Without that check the frames would run off the end of the block and the process would crash.",
        html: two("Task stack (256 KiB)", kv({ "frame 1": "fact n=1000000", "frame 2": "fact n=999999", "...": "...", "frame k": "limit reached" }, "frame k"), "Result", para("A <b>stack overflow</b> error is raised in the task. The process keeps running.")),
      },
    ],
  },

  // --------------------------------------------------------------------------------- front end
  lexer: {
    title: "The lexer consuming one line, token by token",
    frames: [
      {
        title: "Start at offset 0",
        note: "The lexer has one piece of state: a position in the text. At each step it asks which token rule matches the longest run of characters starting here.",
        html: lexFrame(LEX, 0, 0, []),
      },
      {
        title: "\"let\" matches two rules",
        note: "The keyword rule <code>#[token(\"let\")]</code> and the general word rule <code>[a-zA-Z_][a-zA-Z0-9_]*</code> both match three characters. On a tie the exact keyword wins. If the text were <code>letter</code>, the word rule would match six characters and win on length.",
        html: lexFrame(LEX, 0, 3, [T_LET]),
      },
      {
        title: "The space is a token too",
        note: "Whitespace is not skipped. It becomes a <code>Whitespace</code> token. Tokens that carry no meaning for the grammar are called <b>trivia</b>. Keeping them is what lets the formatter and the editor reproduce the file exactly.",
        html: lexFrame(LEX, 3, 4, [T_LET, T_WS]),
      },
      {
        title: "A name",
        note: "<code>n</code> matches only the word rule. The token stores its kind and its start offset. It does not store the text <code>\"n\"</code>: the text can be recovered by slicing the file from this token's start to the next token's start.",
        html: lexFrame(LEX, 4, 5, [T_LET, T_WS, T_N]),
      },
      {
        title: "Symbols and a number",
        note: "<code>=</code> is <code>Equals</code>. <code>42</code> matches the integer rule <code>[0-9][0-9_]*</code>. The lexer does not convert it to the number forty-two. It only records that these two characters form an <code>Integer</code> token.",
        html: lexFrame(LEX, 8, 10, [T_LET, T_WS, T_N, T_WS, T_EQ, T_WS, T_42]),
      },
      {
        title: "A comment needs a helper function",
        note: "After <code>//</code> the token runs to the end of the line. That cannot be written as a fixed string, so the rule calls a small Rust function, <code>line_comment</code>, that finds the line end and also decides which of four comment kinds this is.",
        html: lexFrame(LEX, 12, 17, [T_LET, T_WS, T_N, T_WS, T_EQ, T_WS, T_42, T_SEMI, T_WS, T_COM]),
      },
      {
        title: "End of text: every byte is in exactly one token",
        note: "Ten tokens. Their lengths add up to 17, the length of the line. The result is two parallel arrays: ten kinds and eleven start offsets (the last one is the text length). If the line had contained a character no rule matches, that character would be one token of kind <code>Error</code>, and lexing would continue after it.",
        html: two("kinds", pre(`Let\nWhitespace\nWord\nWhitespace\nEquals\nWhitespace\nInteger\nSemicolon\nWhitespace\nLineComment`, []), "starts", pre(`0\n3\n4\n5\n6\n7\n8\n10\n11\n12\n17   <- text length`, [10])),
      },
    ],
  },

  pratt: {
    title: "Parsing a + b * c - d with binding powers (Rust abridged from expr.rs)",
    frames: [
      {
        title: "Each operator has two numbers",
        note: "A <b>binding power</b> says how strongly an operator holds on to the operand next to it. There is one number for the left side and one for the right. <code>*</code> has higher numbers than <code>+</code>, so it wins the operand between them. The values are the real ones from <code>baml_syntax/src/ops.rs</code>.",
        html: two("Input", pre(`a + b * c - d`, [0]), "Binding powers (left, right)", kv(BP)),
      },
      {
        title: "expr_bp(min_bp = 0): read one operand",
        note: "<code>prefix</code> parses one operand: <code>a</code>. Then the loop looks at the next token without consuming it. It is <code>+</code> with left power 22. 22 is not less than 0, so this call takes the operator.",
        html: split("1.35fr 1fr", "Parser", pre(PRATT, [1, 6, 7, 8]), "State", kv({ "call stack": "expr_bp(0)", lhs: "a", next: "+  (22, 23)", "22 < 0 ?": "no: take it" }, "22 < 0 ?")),
      },
      {
        title: "Recurse for the right side with min_bp = 23",
        note: "The right operand of <code>+</code> is parsed by a new call whose minimum is the operator's right power, 23. That call reads <code>b</code> and sees <code>*</code> with left power 24. 24 is not less than 23, so the inner call takes <code>*</code>. This is the step that makes multiplication nest inside addition.",
        html: split("1.35fr 1fr", "Parser", pre(PRATT, [11, 12]), "State", kv({ "call stack": "expr_bp(0) > expr_bp(23)", lhs: "b", next: "*  (24, 25)", "24 < 23 ?": "no: take it" }, "24 < 23 ?")),
      },
      {
        title: "One level deeper: min_bp = 25",
        note: "The right operand of <code>*</code> is parsed with minimum 25. It reads <code>c</code> and sees <code>-</code> with left power 22. 22 is less than 25, so this call stops and returns <code>c</code>. The <code>-</code> stays in the input for someone else.",
        html: split("1.35fr 1fr", "Parser", pre(PRATT, [8, 9]), "State", kv({ "call stack": "expr_bp(0) > expr_bp(23) > expr_bp(25)", lhs: "c", next: "-  (22, 23)", "22 < 25 ?": "yes: break" }, "22 < 25 ?")),
      },
      {
        title: "Back in expr_bp(23): build b * c, then stop too",
        note: "The middle call allocates a <code>BinaryExpr</code> node for <code>b * c</code>. Its loop looks at <code>-</code> again: 22 is less than 23, so it also stops. The gap between 22 and 23 is what makes <code>-</code> and <code>+</code> left-associative: an operator of the same level cannot be taken by the right-hand call.",
        html: split("1.35fr 1fr", "Parser", pre(PRATT, [13, 14, 8, 9]), "State", kv({ "call stack": "expr_bp(0) > expr_bp(23)", lhs: "(b * c)", next: "-  (22, 23)", "22 < 23 ?": "yes: break" }, "lhs")),
      },
      {
        title: "Back in expr_bp(0): build a + (b * c), then keep looping",
        note: "The outer call builds the <code>+</code> node. Its loop continues: <code>-</code> has left power 22, not less than 0, so it takes it, parses <code>d</code> as the right side, and wraps everything so far as the left side.",
        html: two("Tree", pre(`BinaryExpr  -\n  lhs: BinaryExpr  +\n         lhs: a\n         rhs: BinaryExpr  *\n                lhs: b\n                rhs: c\n  rhs: d`, [0, 1, 3]), "State", kv({ "call stack": "expr_bp(0)", lhs: "((a + (b * c)) - d)", next: "end of input", result: "return lhs" }, "lhs")),
      },
    ],
  },

  recover: {
    title: "The parser on broken input (tree and errors from a real parser snapshot)",
    frames: [
      {
        title: "Three declarations, all damaged",
        note: "This is the input of the parser test <code>missing_pieces_are_reported_once</code>. The function has no name, no parameter type, no return type and no closing brace. The class has no name and no closing brace. A parser that stopped at the first problem would report one error and give the editor nothing to work with.",
        html: one("Input", pre(BROKEN, [0, 1])),
      },
      {
        title: "A required piece is absent: record Missing, do not consume",
        note: "After <code>function</code> the grammar requires a name. The next token is <code>(</code>. The parser reports <code>expected function name, found '('</code>, stores a <code>Missing</code> marker at offset 9 in the <code>name</code> field, and carries on <em>without consuming the parenthesis</em>. The parameter list then parses normally from that same token.",
        html: split("0.7fr 1.3fr", "Input", pre(BROKEN, [0]), "Tree so far", pre(`FunctionDef@0..17\n  kw: Function "function" @0..8\n  name: <missing @9>\n  params: ParamList@9..12\n    l: LParen "(" @9..10\n    ...`, [2])),
      },
      {
        title: "More holes, same treatment",
        note: "The parameter <code>x</code> has no type: <code>Missing</code> at 11. The arrow has no type after it: <code>Missing</code> at 16. Each hole produces exactly one error and the parser keeps going. The field types make this visible in Rust: <code>name: Result&lt;Id&lt;Name&gt;, Missing&gt;</code>.",
        html: split("0.7fr 1.3fr", "Input", pre(BROKEN, [0]), "Tree so far", pre(`FunctionDef@0..17\n  kw: Function "function" @0..8\n  name: <missing @9>\n  params: ParamList@9..12\n    params: Param@10..11\n      name: Name@10..11\n      ascription: TypeAscription@<empty>\n        ty: <missing @11>\n  ret: ReturnType@13..15\n    arrow: Arrow "->" @13..15\n    ty: <missing @16>`, [2, 7, 10])),
      },
      {
        title: "The body never closes: stop at the next declaration",
        note: "Inside the <code>{</code> the parser meets <code>class</code>. A class cannot start inside a function body, so the parser decides the body ended here, records a <code>Missing</code> for the <code>}</code>, and returns to the top level. This is called <b>resynchronising</b>: picking a token where the parser is confident about what it is looking at.",
        html: split("0.7fr 1.3fr", "Input", pre(BROKEN, [1]), "Tree so far", pre(`  body: Block@16..17\n    l: LBrace "{" @16..17\n    r: <missing @18>\nClassDef@18..25\n  kw: Class "class" @18..23\n  name: <missing @24>\n  l: LBrace "{" @24..25\n  r: <missing @26>`, [2, 3])),
      },
      {
        title: "The enum parses, with one complaint",
        note: "The third declaration is structurally fine. Enum variants cannot have types, so <code>int | string</code> is reported, and the variant <code>A</code> is kept.",
        html: split("0.7fr 1.3fr", "Input", pre(BROKEN, [2]), "Tree so far", pre(`EnumDef@26..51\n  kw: Enum "enum" @26..30\n  name: Name@31..32\n    token: Word "E" @31..32\n  l: LBrace "{" @33..34\n  members: EnumVariant@35..49\n    name: Name@35..36\n      token: Word "A" @35..36\n  r: RBrace "}" @50..51`, [5])),
      },
      {
        title: "Result: a complete tree and seven errors",
        note: "The tree has three items. The editor can still offer the outline, highlight the keywords, and complete names inside the enum. Later stages see a function with a missing name and skip what they cannot use.",
        html: stack("Tree", pre(`SourceFile@0..51\n  items: FunctionDef@0..17\n  items: ClassDef@18..25\n  items: EnumDef@26..51`, [1, 2, 3]), "Errors (from the snapshot)", pre(`UnexpectedToken { expected: "function name", found: "'('", range: 9..10 }\nUnexpectedToken { expected: "type annotation", found: "')'", range: 11..12 }\nUnexpectedToken { expected: "type", found: "'{'", range: 16..17 }\nUnexpectedToken { expected: "'}'", found: "class", range: 18..23 }\nUnexpectedToken { expected: "class name", found: "'{'", range: 24..25 }\nUnexpectedToken { expected: "'}'", found: "enum", range: 26..30 }\nInvalidSyntax { message: "enum variants cannot have type annotations", range: 37..49 }`, [])),
      },
    ],
  },

  scopes: {
    title: "Resolving four names by walking the scope chain",
    frames: [
      {
        title: "The question",
        note: "Line 7 mentions four names. For each, the compiler must find the declaration it refers to. A <b>scope</b> is a region of the program together with the names declared directly in it. Scopes nest, so they form a tree.",
        html: two("BAML", pre(SCOPE_SRC, [6]), "Scope tree (innermost last)", qrow([["Package  user", "ok", "base, scale"], ["File", "ok", ""], ["Function  scale", "ok", "param n"], ["Block  (function body)", "ok", "factor"], ["Block  (if branch)", "ok", "bonus"]])),
      },
      {
        title: "bonus: found in the innermost scope",
        note: "The search starts in the scope that contains the expression and checks its <code>let</code> bindings. <code>bonus</code> is declared right there.",
        html: two("BAML", pre(SCOPE_SRC, [5, 6]), "Search for bonus", qrow([["Package  user", "ok", "base, scale"], ["File", "ok", ""], ["Function  scale", "ok", "param n"], ["Block  (function body)", "ok", "factor"], ["Block  (if branch)", "same", "bonus  <- found (step 1)"]])),
      },
      {
        title: "factor: one scope up",
        note: "Not in the innermost block. The search moves to the parent scope and repeats. <code>factor</code> is a <code>let</code> in the function body block.",
        html: two("BAML", pre(SCOPE_SRC, [3, 6]), "Search for factor", qrow([["Package  user", "ok", "base, scale"], ["File", "ok", ""], ["Function  scale", "ok", "param n"], ["Block  (function body)", "same", "factor  <- found (step 2)"], ["Block  (if branch)", "stale", "not here"]])),
      },
      {
        title: "n: a parameter of the enclosing function",
        note: "Two blocks have no <code>n</code>. The function scope holds the parameters, and <code>n</code> is one. All three names so far resolve to <code>Local</code>.",
        html: two("BAML", pre(SCOPE_SRC, [2, 6]), "Search for n", qrow([["Package  user", "ok", "base, scale"], ["File", "ok", ""], ["Function  scale", "same", "param n  <- found (step 3)"], ["Block  (function body)", "stale", "not here"], ["Block  (if branch)", "stale", "not here"]])),
      },
      {
        title: "base: a top-level name of the package",
        note: "No block and no parameter list has <code>base</code>. The last step looks at the top-level names of the file's own package. <code>base</code> is declared there, so it resolves to <code>Item</code>. A name from a different package is never found this way. It has to be written with its path, for example <code>baml.json.stringify</code>.",
        html: two("BAML", pre(SCOPE_SRC, [0, 6]), "Search for base", qrow([["Package  user", "same", "base  <- found (step 4)"], ["File", "stale", ""], ["Function  scale", "stale", "not here"], ["Block  (function body)", "stale", "not here"], ["Block  (if branch)", "stale", "not here"]])),
      },
      {
        title: "Inner declarations hide outer ones",
        note: "Because the search stops at the first match, a <code>let base = 0;</code> inside the function would be found first and the package-level <code>base</code> would not be reached. This is called <b>shadowing</b>. A name that is found nowhere is reported as an error at that expression.",
        html: stack("crates/baml_compiler2_hir/src/resolve.rs", pre(`/// Resolution order (innermost scope first):\n/// 1. Let-bindings in the current scope\n/// 2. Parameters of the enclosing Function/Lambda scope\n/// 3. Walk ancestor scopes repeating 1-2\n/// 4. Package-level names in the file's own namespace\n///\n/// There is no step 5: a name outside the file's own\n/// namespace is written qualified.`, [1, 2, 3, 4]), "Results", kv({ bonus: "Local (let, if block)", factor: "Local (let, body)", n: "Local (parameter 0)", base: "Item (package user)" })),
      },
    ],
  },

  "llm-desugar": {
    title: "What an LLM function becomes after the AST stage",
    frames: [
      {
        title: "Special syntax in the source",
        note: "A function whose body is <code>client:</code> and <code>prompt:</code> is BAML's syntax for calling a language model. The syntax tree records it as written, with a body kind of its own.",
        html: one("BAML", pre(LLM_SRC, [1, 2])),
      },
      {
        title: "AST lowering replaces the body with an ordinary expression",
        note: "To <b>desugar</b> means to rewrite a convenient syntax into the plainer constructs it stands for. The AST stage replaces the declarative body with an expression that builds an <code>ai.FunctionSpec</code> value and runs it through <code>ai.Agent</code>. The original client and prompt are kept on the side as metadata.",
        html: stack("crates/baml_compiler2_ast/src/ast.rs", pre(`pub enum DeclarativeMeta {\n    /// LLM function metadata (client name, prompt template).\n    /// Present only for functions declared with\n    /// { client ...; prompt ... } syntax.\n    /// The body is desugared to a synthetic Expr that constructs\n    /// an ai.FunctionSpec and runs it through ai.Agent, while\n    /// this field preserves the original declaration metadata.\n    Llm(LlmBodyDef),\n}`, [4, 5]), "After lowering (sketch)", pre(`function QuotedPrompt(topic, ...) -> string {\n    // build the spec, pick a client, run the agent\n    ai.Agent.new(...).run(QuotedPrompt@spec(topic), ...)\n}`, [2])),
      },
      {
        title: "Companion functions are generated next to it",
        note: "The same stage synthesises helper functions named after the original with an <code>@</code> suffix. These names are from the real MIR snapshot of this fixture.",
        html: qrow([["QuotedPrompt", "same", "the function you call: runs the model"], ["QuotedPrompt@spec", "new", "returns the ai.FunctionSpec<string>, not yet run"], ["QuotedPrompt@render_prompt", "new", "returns the ai.Prompt"], ["QuotedPrompt@build_request", "new", "returns the baml.http.Request"], ["QuotedPrompt@parse", "new", "parses a model reply into the return type"], ["QuotedPrompt@stream", "new", "the streaming variant"]]),
      },
      {
        title: "Proof: the MIR is ordinary calls",
        note: "Two lines from the MIR of <code>QuotedPrompt</code>. There is no LLM instruction. There is a call to the companion and a call to a method of <code>ai.Agent</code>. Name resolution, type inference, MIR and the backend needed no special case for LLM functions.",
        html: one("ns_llm_quoted_prompt/mir.snap (two lines; scroll sideways)", pre(`_13 = call const fn user.fixtures.llm_quoted_prompt.QuotedPrompt@spec(copy _1) -> [bb8];\n...\n_8 = call const fn ai.<(ai.Agent as ai.Runner)>.run<copy _15>(copy _9, copy _13, copy _14) -> [bb10];`, [0, 2])),
      },
    ],
  },

  keystroke: {
    title: "The 20 ms after you save: queries run only when something asks",
    frames: [
      {
        title: "Before the save: everything is cached",
        note: "A <b>query</b> is a function whose result the database stores together with the list of other queries it read while running. The names here are the real function names. An <b>input</b> is a value set from outside: the text of a file.",
        html: qrow([["SourceFile.text", "ok", "input"], ["parse_typed(file)", "ok", "cached"], ["file_ast(file)", "ok", "cached"], ["file_semantic_index(file)", "ok", "cached"], ["function_body(helper)", "ok", "cached"], ["infer_function_body(helper)", "ok", "cached"], ["lower_package(user, O2)", "ok", "cached from the last baml run"]]),
      },
      {
        title: "0 ms: the editor sends the new text",
        note: "The language server calls <code>file.set_text(db).to(new_text)</code>. That is the whole reaction to the save. No query runs. The database only notes that this input changed in a new <b>revision</b>, a counter that goes up on every input change.",
        html: qrow([["SourceFile.text", "new", "set: revision 41 -> 42"], ["parse_typed(file)", "stale", "not checked yet"], ["file_ast(file)", "stale", "not checked yet"], ["file_semantic_index(file)", "stale", "not checked yet"], ["function_body(helper)", "stale", "not checked yet"], ["infer_function_body(helper)", "stale", "not checked yet"], ["lower_package(user, O2)", "stale", "not checked yet"]]),
      },
      {
        title: "1 ms: the editor asks for diagnostics",
        note: "Now something wants a result: the type errors of this file. That needs <code>infer_function_body</code> for each function. The database checks the first one: is anything it read last time newer than its stored result? It follows the recorded dependencies downwards to find out.",
        html: qrow([["SourceFile.text", "new", "changed in revision 42"], ["parse_typed(file)", "stale", "depends on the text: must re-run"], ["file_ast(file)", "stale", "waiting for parse"], ["file_semantic_index(file)", "stale", "waiting"], ["function_body(helper)", "stale", "waiting"], ["infer_function_body(helper)", "stale", "ASKED: checking its inputs"], ["lower_package(user, O2)", "stale", "nobody asked"]]),
      },
      {
        title: "2 to 10 ms: re-run from the bottom, compare on the way up",
        note: "The parse re-runs because its input changed. Each query above it re-runs only if something it read came back different. Here the edit was inside <code>helper</code>, so its body and its types are recomputed.",
        html: qrow([["SourceFile.text", "new", "changed"], ["parse_typed(file)", "new", "re-ran: new tree"], ["file_ast(file)", "new", "re-ran"], ["file_semantic_index(file)", "new", "re-ran"], ["function_body(helper)", "new", "re-ran: different body"], ["infer_function_body(helper)", "new", "re-ran: new types and errors"], ["lower_package(user, O2)", "stale", "nobody asked"]]),
      },
      {
        title: "The other functions in the file",
        note: "The file was re-parsed, so <code>function_body(main)</code> must be checked too. It re-runs and produces a body equal to the old one, because the edit did not touch <code>main</code> and bodies do not contain source positions. Equal output means <code>infer_function_body(main)</code> is still valid and is returned from the cache.",
        html: qrow([["parse_typed(file)", "new", "re-ran: new tree"], ["function_body(main)", "same", "re-ran: equal to before"], ["infer_function_body(main)", "ok", "reused, did not run"], ["function_body(helper)", "new", "re-ran: different"], ["infer_function_body(helper)", "new", "re-ran"]]),
      },
      {
        title: "20 ms: squiggles appear. MIR was never touched",
        note: "Diagnostics do not need MIR, so <code>lower_package</code> did not run. It stays marked as possibly out of date until a command that needs code asks for it, for example <code>baml run</code>. Work that nobody asks for is not done. This is called <b>demand-driven</b> or lazy evaluation.",
        html: qrow([["SourceFile.text", "ok", "revision 42"], ["parse_typed(file)", "ok", "fresh"], ["file_ast(file)", "ok", "fresh"], ["file_semantic_index(file)", "ok", "fresh"], ["function_body(helper)", "ok", "fresh"], ["infer_function_body(helper)", "ok", "fresh"], ["lower_package(user, O2)", "stale", "still not checked: nobody asked"]]),
      },
    ],
  },

  "sig-change": {
    title: "The opposite case: you change a signature",
    frames: [
      {
        title: "The edit",
        note: "This time the edit changes what callers can see: <code>helper</code> now returns <code>string</code> instead of <code>int</code>. <code>main</code> calls <code>helper</code> and adds 1 to the result.",
        html: stack("Before", pre(`function helper(x: int) -> int { x * 2 }\n\nfunction main() -> int {\n    helper(20) + 1\n}`, [0]), "After", pre(`function helper(x: int) -> string { "v" }\n\nfunction main() -> int {\n    helper(20) + 1\n}`, [0])),
      },
      {
        title: "The signature query re-runs and returns a different value",
        note: "<code>function_signature(helper)</code> reads the item for <code>helper</code>. Its result is compared with the stored one. They differ.",
        html: qrow([["SourceFile.text", "new", "changed"], ["parse_typed(file)", "new", "re-ran"], ["function_signature(helper)", "new", "re-ran: DIFFERENT  (-> string)"], ["function_body(helper)", "new", "re-ran: different"], ["infer_function_body(helper)", "stale", "must re-run"], ["infer_function_body(main)", "stale", "read signature(helper): must re-run"]]),
      },
      {
        title: "Every query that read it is invalidated",
        note: "<code>infer_function_body(main)</code> read <code>helper</code>'s signature when it typed the call. One of its recorded inputs changed, so it re-runs, even though the text of <code>main</code> is the same as before.",
        html: qrow([["function_signature(helper)", "new", "different"], ["infer_function_body(helper)", "new", "re-ran"], ["function_body(main)", "same", "re-ran: equal to before"], ["infer_function_body(main)", "new", "re-ran: now reports a type error at helper(20) + 1"]]),
      },
      {
        title: "The rule that covers both cases",
        note: "A cached result is reused when every query it read returns a value equal to last time. A body edit leaves the signature equal, so callers are reused. A signature edit does not. Nobody wrote a rule about bodies and signatures. It falls out of which queries each query reads.",
        html: two("Edit inside helper's body", kv({ "signature(helper)": "equal", "infer(main)": "reused" }, "infer(main)"), "Edit to helper's signature", kv({ "signature(helper)": "different", "infer(main)": "re-run" }, "infer(main)")),
      },
    ],
  },
};
