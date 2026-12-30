// Interactive diagrams. Each widget is a function (element, dataset) that fills the element.
import { esc, highlight } from "./h.js";
import { FRAMES, CLASSIFY, STAGES } from "../content/data.js";
import { registerAnimated } from "./anim.js";
import { registerMachine } from "./machine.js";
import { registerPlayer } from "./player.js";

const WIDGETS = {};
const timers = new Set();

export function mountWidgets(root) {
  for (const t of timers) clearInterval(t);
  timers.clear();
  root.querySelectorAll("[data-widget]").forEach((el) => {
    const fn = WIDGETS[el.dataset.widget];
    if (fn) fn(el, el.dataset);
    else el.textContent = `unknown widget ${el.dataset.widget}`;
  });
}

const shell = (el, title, controls = "") => {
  el.innerHTML = `<div class="w-head"><span class="w-title">${esc(title)}</span>${controls}</div><div class="w-body"></div><div class="w-note"></div>`;
  return { body: el.querySelector(".w-body"), note: el.querySelector(".w-note"), head: el.querySelector(".w-head") };
};

// Prev / next / play controls over `count` steps. Calls `show(i)` on every change.
function stepper(head, count, show, { interval = 1100 } = {}) {
  const box = document.createElement("div");
  box.className = "w-row";
  box.innerHTML = `<span class="step-count"></span><button class="btn" data-a="reset">Reset</button><button class="btn" data-a="prev">← Back</button><button class="btn primary" data-a="next">Step →</button><button class="btn" data-a="play">Play</button>`;
  head.append(box);
  let i = 0;
  let timer = null;
  const stop = () => {
    clearInterval(timer);
    timers.delete(timer);
    timer = null;
    box.querySelector("[data-a=play]").textContent = "Play";
  };
  const go = (n) => {
    i = Math.max(0, Math.min(count() - 1, n));
    box.querySelector(".step-count").textContent = `${i + 1} / ${count()}`;
    box.querySelector("[data-a=prev]").disabled = i === 0;
    box.querySelector("[data-a=next]").disabled = i === count() - 1;
    if (i === count() - 1) stop();
    show(i);
  };
  box.onclick = (e) => {
    const a = e.target.dataset.a;
    if (!a) return;
    if (a === "play") {
      if (timer) return stop();
      if (i === count() - 1) go(0);
      timer = setInterval(() => go(i + 1), interval);
      timers.add(timer);
      e.target.textContent = "Pause";
    } else {
      stop();
      go(a === "reset" ? 0 : a === "prev" ? i - 1 : i + 1);
    }
  };
  go(0);
  return { go };
}

// ---------------------------------------------------------------- frames
// A scripted sequence: each frame has a picture (html) and a caption.
WIDGETS.frames = (el, d) => {
  const set = FRAMES[d.id];
  const { body, note, head } = shell(el, set.title);
  stepper(head, () => set.frames.length, (i) => {
    const f = set.frames[i];
    body.innerHTML = f.html;
    body.animate?.([{ opacity: 0.35, transform: "translateY(3px)" }, { opacity: 1, transform: "none" }], { duration: 260, easing: "ease-out" });
    note.innerHTML = `<b>${esc(f.title)}.</b> ${f.note}`;
  }, { interval: 2600 });
};

// ---------------------------------------------------------------- classify
// A card game: sort each card into one of two bins.
WIDGETS.classify = (el, d) => {
  const set = CLASSIFY[d.id];
  const { body, note } = shell(el, set.title);
  let i = 0;
  let score = 0;
  const draw = () => {
    if (i >= set.items.length) {
      body.innerHTML = `<div class="verdict ${score === set.items.length ? "ok" : "mid"}"><b>${score} of ${set.items.length} on the first try.</b> ${set.done || ""}</div>
        <div class="classify-actions"><button class="btn" data-again>Play again</button></div>`;
      note.textContent = "";
      body.querySelector("[data-again]").onclick = () => ((i = 0), (score = 0), draw());
      return;
    }
    const it = set.items[i];
    body.innerHTML = `<div class="classify-card"><div class="w-label">Card ${i + 1} of ${set.items.length} · ${esc(set.prompt)}</div>
      <figure class="code" style="margin:10px 0 0"><pre>${highlight(it.code)}</pre></figure>
      <div class="classify-actions">${set.bins.map((b, n) => `<button class="btn" data-bin="${n}">${esc(b)}</button>`).join("")}</div><div class="out"></div></div>`;
    note.textContent = "Choose a bin.";
    let tried = false;
    body.querySelectorAll("[data-bin]").forEach((b) => {
      b.onclick = () => {
        const ok = Number(b.dataset.bin) === it.answer;
        if (ok && !tried) score++;
        tried = true;
        body.querySelector(".out").innerHTML = `<div class="verdict ${ok ? "ok" : "no"}"><b>${ok ? "Yes." : "No."}</b> ${ok ? it.why : (set.wrong || "Not that bin. Try the other one.")}</div>${ok ? `<div class="classify-actions"><button class="btn primary" data-next>Next card →</button></div>` : ""}`;
        if (ok) {
          body.querySelectorAll("[data-bin]").forEach((x) => (x.disabled = true));
          body.querySelector("[data-next]").onclick = () => (i++, draw());
        }
      };
    });
  };
  draw();
};

// ---------------------------------------------------------------- pipeline
WIDGETS.pipeline = (el) => {
  const { body, note } = shell(el, "The pipeline: click a stage");
  body.innerHTML = `<div class="stages">${STAGES.map((s, i) => `<button class="stage ${s.planned ? "planned" : ""}" data-i="${i}"><b>${esc(s.name)}</b><small>${esc(s.crate)}</small></button>`).join("")}</div><div class="card"></div>`;
  const show = (i) => {
    const s = STAGES[i];
    body.querySelectorAll(".stage").forEach((b, n) => b.classList.toggle("on", n === i));
    body.querySelector(".card").innerHTML = `<div class="stage-card">
      <div class="panel"><h6>Goes in</h6><pre style="padding:0">${highlight(s.in)}</pre></div>
      <div class="panel"><h6>Comes out</h6><pre style="padding:0">${highlight(s.out)}</pre></div></div>`;
    note.innerHTML = `<b>${esc(s.name)}.</b> ${s.what} <span style="color:var(--accent)">${s.like}</span>`;
  };
  body.onclick = (e) => {
    const b = e.target.closest(".stage");
    if (b) show(Number(b.dataset.i));
  };
  show(0);
};

// ---------------------------------------------------------------- expression lab
// One arithmetic expression, followed through every representation in the tour.
function lex(src) {
  const out = [];
  const re = /\s*(?:(\d+)|([A-Za-z_]\w*)|([-+*/()])|(\S))/y;
  let m;
  while (re.lastIndex < src.length && (m = re.exec(src))) {
    if (m[1]) out.push({ k: "num", t: m[1] });
    else if (m[2]) out.push({ k: "id", t: m[2] });
    else if (m[3]) out.push({ k: "op", t: m[3] });
    else if (m[4]) out.push({ k: "err", t: m[4] });
  }
  return out;
}
const PREC = { "+": 1, "-": 1, "*": 2, "/": 2 };
function parse(tokens) {
  let p = 0;
  const peek = () => tokens[p];
  const atom = () => {
    const t = tokens[p++];
    if (!t) throw new Error("the expression ends too early");
    if (t.k === "num") return { t: "num", v: Number(t.t) };
    if (t.k === "id") return { t: "var", n: t.t };
    if (t.t === "(") {
      const e = expr(0);
      if (tokens[p++]?.t !== ")") throw new Error("missing a closing parenthesis");
      return e;
    }
    throw new Error(`did not expect "${t.t}" here`);
  };
  // Precedence climbing: keep absorbing operators that bind at least as tightly as `min`.
  const expr = (min) => {
    let left = atom();
    while (peek() && PREC[peek().t] >= Math.max(min, 1)) {
      const op = tokens[p++].t;
      left = { t: "bin", op, l: left, r: expr(PREC[op] + 1) };
    }
    return left;
  };
  const e = expr(0);
  if (p < tokens.length) throw new Error(`did not expect "${tokens[p].t}" here`);
  return e;
}
const vars = (e, acc = []) => {
  if (e.t === "var" && !acc.includes(e.n)) acc.push(e.n);
  if (e.t === "bin") vars(e.l, acc), vars(e.r, acc);
  return acc;
};
const APPLY = { "+": (a, b) => a + b, "-": (a, b) => a - b, "*": (a, b) => a * b, "/": (a, b) => (b === 0 ? null : Math.trunc(a / b)) }; // null: division by zero traps
function fold(e) {
  if (e.t !== "bin") return e;
  const l = fold(e.l);
  const r = fold(e.r);
  if (l.t === "num" && r.t === "num") {
    const v = APPLY[e.op](l.v, r.v);
    // Never fold a division by zero: the trap has to happen at run time.
    if (v !== null) return { t: "num", v, folded: true };
    return { ...e, l, r };
  }
  if ((e.op === "*" || e.op === "/") && r.t === "num" && r.v === 1) return l;
  if (e.op === "*" && l.t === "num" && l.v === 1) return r;
  if ((e.op === "+" || e.op === "-") && r.t === "num" && r.v === 0) return l;
  if (e.op === "+" && l.t === "num" && l.v === 0) return r;
  return { ...e, l, r };
}

function treeSvg(e) {
  let nextX = 0;
  const nodes = [];
  const edges = [];
  const place = (n, depth) => {
    let x;
    if (n.t === "bin") {
      const a = place(n.l, depth + 1);
      const b = place(n.r, depth + 1);
      x = (a.x + b.x) / 2;
      edges.push([x, depth, a.x, depth + 1], [x, depth, b.x, depth + 1]);
    } else x = nextX++;
    const node = { x, depth, label: n.t === "bin" ? n.op : n.t === "num" ? n.v : n.n, op: n.t === "bin" };
    nodes.push(node);
    return node;
  };
  place(e, 0);
  const maxD = Math.max(...nodes.map((n) => n.depth));
  const W = Math.max(nextX, 2) * 64;
  const X = (x) => 32 + x * 64;
  const Y = (d) => 26 + d * 56;
  return `<svg class="dia tree" viewBox="0 0 ${W} ${Y(maxD) + 26}" style="max-width:${W}px;margin:0 auto">
    ${edges.map(([a, b, c, d]) => `<line x1="${X(a)}" y1="${Y(b)}" x2="${X(c)}" y2="${Y(d)}"/>`).join("")}
    ${nodes.map((n, i) => `<g class="${n.op ? "opn" : ""}" style="animation-delay:${i * 40}ms"><circle cx="${X(n.x)}" cy="${Y(n.depth)}" r="17"/><text x="${X(n.x)}" y="${Y(n.depth)}">${esc(n.label)}</text></g>`).join("")}</svg>`;
}

const OPNAME = { "+": "Add", "-": "Sub", "*": "Mul", "/": "Div" };
function toMir(e, params) {
  const lines = [];
  let n = params.length;
  const opnd = (x) => (x.t === "num" ? `const ${x.v}` : x.t === "var" ? `copy _${params.indexOf(x.n) + 1}` : `move ${walk(x)}`);
  const walk = (x) => {
    const l = opnd(x.l);
    const r = opnd(x.r);
    const dst = `_${++n}`;
    lines.push(`${dst} = ${OPNAME[x.op]}(${l}, ${r});`);
    return dst;
  };
  lines.push(`_0 = ${e.t === "bin" ? `move ${walk(e)}` : opnd(e)};`);
  return [`fn f(${params.map((p) => `${p}: int`).join(", ")}) -> int {`, ...params.map((p, i) => `    let _${i + 1}: int // ${p} // param`), "    bb0: {", ...lines.map((l) => `        ${l}`), "        return;", "    }", "}"].join("\n");
}
function toClif(e, params) {
  const lines = [];
  let n = params.length;
  const ins = { "+": "iadd", "-": "isub", "*": "imul", "/": "sdiv" };
  const walk = (x) => {
    if (x.t === "var") return `v${params.indexOf(x.n)}`;
    if (x.t === "num") return lines.push(`v${n} = iconst.i64 ${x.v}`), `v${n++}`;
    const l = walk(x.l);
    const r = walk(x.r);
    lines.push(`v${n} = ${ins[x.op]} ${l}, ${r}`);
    return `v${n++}`;
  };
  const res = walk(e);
  return [`function %f(${params.map(() => "i64").join(", ")}) -> i64 tail {`, `block0(${params.map((_, i) => `v${i}: i64`).join(", ")}):`, ...lines.map((l) => `    ${l}`), `    return ${res}`, "}"].join("\n");
}
function toArm(e, params) {
  const lines = [];
  let t = Math.max(9, params.length); // temporaries start above the argument registers
  const ins = { "+": "add ", "-": "sub ", "*": "mul ", "/": "sdiv" };
  // This toy never reuses a register, so it can run out. x28 is the last general-purpose one.
  const temp = () => {
    if (t > 28) throw new Error("out of registers");
    return t;
  };
  if (params.length > 8) throw new Error("out of registers");
  const walk = (x) => {
    if (x.t === "var") return `x${params.indexOf(x.n)}`;
    if (x.t === "num") return lines.push(`mov  x${temp()}, #${x.v}`), `x${t++}`;
    const l = walk(x.l);
    const r = walk(x.r);
    lines.push(`${ins[x.op]} x${temp()}, ${l}, ${r}`);
    return `x${t++}`;
  };
  const res = walk(e);
  if (res !== "x0") lines.push(`mov  x0, ${res}        ; the result goes back in x0`);
  return [`f:                      ; ${params.map((p, i) => `${p} in x${i}`).join(", ") || "no arguments"}`, ...lines.map((l) => `    ${l}`), "    ret"].join("\n");
}
function toWasm(e) {
  const out = [];
  const ins = { "+": "i64.add", "-": "i64.sub", "*": "i64.mul", "/": "i64.div_s" };
  const walk = (x) => {
    if (x.t === "var") out.push({ text: `local.get $${x.n}`, v: x.n });
    else if (x.t === "num") out.push({ text: `i64.const ${x.v}`, c: x.v });
    else walk(x.l), walk(x.r), out.push({ text: ins[x.op], op: x.op });
  };
  walk(e);
  return out;
}

let labExpr = "";
let labEdited = false; // only carry the expression across pages once the reader has typed one
const LAB_VIEWS = { tokens: "Tokens", tree: "Tree", mir: "MIR", clif: "Cranelift IR", arm: "arm64", wasm: "Wasm" };
WIDGETS.lab = (el, d) => {
  const views = (d.views || "tokens,tree").split(",");
  const { body, note, head } = shell(el, "Expression lab: edit the expression");
  const tabs = document.createElement("div");
  tabs.className = "tabs";
  tabs.innerHTML = views.map((v) => `<button data-v="${v}">${LAB_VIEWS[v]}</button>`).join("");
  head.append(tabs);
  body.innerHTML = `<input class="w-input" spellcheck="false" aria-label="Expression" maxlength="120"><div class="w-label lab-cut" hidden style="margin-top:6px">The pasted text was cut to the 120-character limit.</div><div class="w-row" style="margin-top:10px"></div><div class="view" style="margin-top:14px"></div>`;
  const input = body.querySelector("input");
  const opts = body.querySelector(".w-row");
  const view = body.querySelector(".view");
  input.value = labEdited ? labExpr : d.expr || "a + b * c";
  let cur = views[0];
  let optimise = false;
  let pc = 0;
  const draw = () => {
    labExpr = input.value;
    tabs.querySelectorAll("button").forEach((b) => b.classList.toggle("on", b.dataset.v === cur));
    opts.innerHTML = "";
    const tokens = lex(input.value);
    if (cur === "tokens") {
      view.innerHTML = `<div class="chips">${tokens.map((t, i) => `<span class="chip ${t.k}" style="animation-delay:${i * 30}ms">${esc(t.t)}<small>${{ num: "int", id: "word", op: "symbol", err: "error" }[t.k]}</small></span>`).join("")}</div>`;
      note.innerHTML = `<b>${tokens.length} tokens.</b> The lexer only groups characters. It has no idea yet that <code>*</code> binds tighter than <code>+</code>. Try an illegal character such as <code>@</code>.`;
      return;
    }
    let ast;
    try {
      if (tokens.some((t) => t.k === "err")) throw new Error(`"${tokens.find((t) => t.k === "err").t}" is not a character this toy language knows`);
      ast = parse(tokens);
    } catch (err) {
      view.innerHTML = `<div class="verdict no"><b>Syntax error:</b> ${esc(err.message)}.</div>`;
      note.textContent = "A real parser records the error, inserts a placeholder node, and keeps going so the editor still works.";
      return;
    }
    const params = vars(ast);
    if (cur === "mir" || cur === "clif" || cur === "arm") {
      opts.innerHTML = `<label class="w-label"><input type="checkbox" ${optimise ? "checked" : ""}> fold constants and remove <code>x * 1</code>, <code>x + 0</code> first</label>`;
      opts.querySelector("input").onchange = (e) => ((optimise = e.target.checked), draw());
    }
    const e = optimise ? fold(ast) : ast;
    if (cur === "tree") {
      view.innerHTML = treeSvg(ast);
      note.innerHTML = `<b>The tree encodes precedence.</b> Whatever sits lower is computed first. Compare <code>a + b * c</code> with <code>(a + b) * c</code>.`;
    } else if (cur === "mir") {
      view.innerHTML = `<figure class="code" style="margin:0"><pre>${highlight(toMir(e, params))}</pre></figure>`;
      note.innerHTML = `<b>The tree is now a list.</b> Every operation gets a numbered local and takes at most two inputs. <code>_0</code> is the return slot and parameters start at <code>_1</code>, as in real BAML MIR. Try <code>a * 1 + 2 * 3</code> with the checkbox on.`;
    } else if (cur === "clif") {
      view.innerHTML = `<figure class="code" style="margin:0"><pre>${highlight(toClif(e, params))}</pre></figure>`;
      note.innerHTML = `<b>Cranelift IR.</b> Each <code>v</code> is assigned exactly once (SSA). The types are machine types now: <code>i64</code>, not <code>int</code>.`;
    } else if (cur === "arm") {
      let asm;
      try {
        asm = toArm(e, params);
      } catch {
        view.innerHTML = `<div class="verdict mid"><b>This toy ran out of registers.</b> It gives every intermediate result a fresh register and arm64 has about thirty. Try a shorter expression.</div>`;
        note.innerHTML = `<b>This is the problem a register allocator solves.</b> A real one notices that most of these values are dead after one use and reuses their registers, and spills to the stack only when it must.`;
        return;
      }
      view.innerHTML = `<figure class="code" style="margin:0"><pre>${highlight(asm)}</pre></figure>`;
      note.innerHTML = `<b>Illustrative arm64.</b> Values now live in a fixed set of registers. This toy never reuses one; the real register allocator does, and spills to the stack when it runs out.`;
    } else if (cur === "wasm") {
      const prog = toWasm(ast);
      pc = Math.min(pc, prog.length);
      const env = Object.fromEntries(params.map((p, i) => [p, i + 2]));
      const stack = [];
      let trapped = false;
      for (const ins of prog.slice(0, pc)) {
        if (ins.v) stack.push(env[ins.v]);
        else if (ins.c != null) stack.push(ins.c);
        else {
          const b = stack.pop();
          const a = stack.pop();
          const v = APPLY[ins.op](a, b);
          if (v === null) {
            trapped = true;
            pc = prog.indexOf(ins) + 1;
            break; // the divide stays highlighted: execution stopped on it
          }
          stack.push(v);
        }
      }
      const cur_ = trapped ? pc - 1 : pc; // the instruction to highlight
      opts.innerHTML = `<button class="btn" data-a="0">Reset</button><button class="btn primary" data-a="1" ${pc >= prog.length || trapped ? "disabled" : ""}>Step →</button><span class="w-label">with ${params.map((p) => `${p} = ${env[p]}`).join(", ") || "no variables"}</span>`;
      opts.onclick = (ev) => {
        const a = ev.target.dataset.a;
        if (a == null) return;
        pc = a === "0" ? 0 : pc + 1;
        draw();
      };
      view.innerHTML = `<div class="split"><div class="panel"><h6>Instructions</h6><ol class="lines">${prog.map((ins, i) => `<li class="${i === cur_ ? "on" : i < cur_ ? "gone" : ""}">${highlight(ins.text)}</li>`).join("")}</ol></div>
        <div class="panel"><h6>Operand stack</h6><div class="stack">${stack.map((v) => `<div>${v}</div>`).join("")}</div></div></div>`;
      note.innerHTML = trapped ? `<b>Trap.</b> <code>i64.div_s</code> by zero stops the program. Wasm defines this as a trap; it never produces a value.` : pc >= prog.length ? `<b>Done.</b> One value is left on the stack: the result, ${stack[0]}.` : `<b>No registers, no numbered temporaries.</b> Instructions push and pop an implicit stack. This is the tree walked left, right, then operator.`;
    }
  };
  tabs.onclick = (e) => e.target.dataset.v && ((cur = e.target.dataset.v), (pc = 0), draw());
  const cut = body.querySelector(".lab-cut");
  let pasteCut = false;
  input.onpaste = (e) => {
    const kept = input.value.length - (input.selectionEnd - input.selectionStart);
    pasteCut = (e.clipboardData?.getData("text") || "").length > 120 - kept;
    // A paste into a full field changes nothing and fires no input event: show the notice now and disarm.
    setTimeout(() => {
      if (pasteCut) cut.hidden = false;
      pasteCut = false;
    });
  };
  input.oninput = () => {
    cut.hidden = !pasteCut;
    pasteCut = false;
    labEdited = true;
    pc = 0;
    draw();
  };
  draw();
};

// ---------------------------------------------------------------- CFG stepper
// A toy interpreter over four basic blocks, so the reader can watch control move along edges.
const CFG = {
  blocks: {
    bb0: { x: 170, y: 10, s: ["_2 = const 0", "_3 = const 1"], t: "goto -> bb1" },
    bb1: { x: 170, y: 120, s: ["_4 = Le(copy _3, copy _1)"], t: "branch copy _4 -> [bb2, bb3]" },
    bb2: { x: 20, y: 230, s: ["_2 = Add(copy _2, copy _3)", "_3 = Add(copy _3, const 1)"], t: "goto -> bb1" },
    bb3: { x: 330, y: 230, s: ["_0 = copy _2"], t: "return" },
  },
  edges: { "bb0>bb1": "M290 88 V120", "bb1>bb2": "M230 184 C230 210 140 205 140 230", "bb1>bb3": "M350 184 C350 210 450 205 450 230", "bb2>bb1": "M20 262 C-14 240 -10 150 170 150" },
};
function cfgTrace(n) {
  const env = { _0: "?", _1: n, _2: "?", _3: "?", _4: "?" };
  const steps = [];
  let bb = "bb0";
  const snap = (line, edge, chg) => steps.push({ bb, line, edge, env: { ...env }, chg });
  for (let guard = 0; guard < 200; guard++) {
    if (bb === "bb0") (env._2 = 0), snap(0, null, "_2"), (env._3 = 1), snap(1, null, "_3"), snap(2, "bb0>bb1"), (bb = "bb1");
    else if (bb === "bb1") {
      env._4 = env._3 <= env._1;
      snap(0, null, "_4");
      const to = env._4 ? "bb2" : "bb3";
      snap(1, `bb1>${to}`);
      bb = to;
    } else if (bb === "bb2") (env._2 += env._3), snap(0, null, "_2"), (env._3 += 1), snap(1, null, "_3"), snap(2, "bb2>bb1"), (bb = "bb1");
    else {
      env._0 = env._2;
      snap(0, null, "_0");
      snap(1, null);
      break;
    }
  }
  return steps;
}
WIDGETS.cfg = (el) => {
  const { body, note, head } = shell(el, "Run the control-flow graph");
  const pick = document.createElement("label");
  pick.className = "w-label";
  pick.innerHTML = `n = <select>${[0, 1, 2, 3, 4].map((n) => `<option ${n === 3 ? "selected" : ""}>${n}</option>`).join("")}</select>`;
  head.append(pick);
  let trace = cfgTrace(3);
  const names = { _0: "return", _1: "n", _2: "total", _3: "i", _4: "(i <= n)" };
  const st = stepper(head, () => trace.length, (i) => {
    const s = trace[i];
    const blk = Object.entries(CFG.blocks)
      .map(([id, b]) => {
        const rows = [...b.s, b.t];
        return `<g class="blk ${id === s.bb ? "on" : ""}"><rect x="${b.x}" y="${b.y}" width="240" height="${28 + rows.length * 18}" rx="7"/>
          <text class="name" x="${b.x + 10}" y="${b.y + 17}">${id}</text>
          ${rows.map((r, n) => `<text class="${id === s.bb && n === s.line ? "cur" : ""}" x="${b.x + 10}" y="${b.y + 35 + n * 18}">${esc(r)}</text>`).join("")}</g>`;
      })
      .join("");
    const fixed = blk;
    const edges = Object.entries(CFG.edges).map(([k, p]) => `<path class="edge ${k === s.edge ? "on" : ""}" d="${p}" marker-end="url(#ah)"/>`).join("");
    body.innerHTML = `<div class="split" style="grid-template-columns:minmax(0,2.6fr) minmax(0,1fr)"><svg class="dia cfg" viewBox="-24 0 600 322"><defs><marker id="ah" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0L10 5L0 10z" fill="currentColor" style="color:var(--fg-3)"/></marker></defs>${edges}${fixed}</svg>
      <div class="panel"><h6>Locals</h6><div class="kv">${Object.entries(s.env).map(([k, v]) => `<span>${k} <small>${names[k]}</small></span><span class="${k === s.chg ? "chg" : ""}">${v}</span>`).join("")}</div></div></div>`;
    const b = CFG.blocks[s.bb];
    const text = [...b.s, b.t][s.line];
    note.innerHTML = s.edge
      ? `<b>Terminator.</b> <code>${esc(text)}</code> ends ${s.bb} and picks the next block. ${s.edge === "bb2>bb1" ? "This edge points backwards: that is what a loop looks like in a graph." : ""}`
      : text === "return"
        ? `<b>Return.</b> The answer is in <code>_0</code>: ${s.env._0}.`
        : `<b>Statement.</b> <code>${esc(text)}</code> runs; statements inside a block always run one after another with no jumps.`;
  }, { interval: 700 });
  pick.querySelector("select").onchange = (e) => ((trace = cfgTrace(Number(e.target.value))), st.go(0));
};

// ---------------------------------------------------------------- GC simulator
const HEAP = {
  roots: [
    { id: "r0", label: "stack: user", x: 20, y: 30, to: "A" },
    { id: "r1", label: "stack: cache", x: 20, y: 130, to: "D" },
    { id: "r2", label: "global: cfg", x: 20, y: 230, to: "G" },
  ],
  objs: { A: [220, 30], B: [390, 10], C: [390, 80], D: [220, 130], E: [390, 150], F: [540, 115], G: [220, 230], H: [390, 230], I: [540, 230] },
  refs: [["A", "B"], ["A", "C"], ["D", "E"], ["E", "F"], ["C", "E"], ["G", "H"], ["H", "I"], ["I", "H"]],
};
WIDGETS.gc = (el) => {
  const { body, note, head } = shell(el, "Collector: cut references, then collect");
  const ctl = document.createElement("div");
  ctl.className = "w-row";
  ctl.innerHTML = `<button class="btn" data-a="reset">Reset</button><button class="btn primary" data-a="go">Collect</button>`;
  head.append(ctl);
  let cut = new Set();
  let marked = new Set();
  let phase = "idle";
  let gone = new Set();
  let run = 0; // bumped on reset so callbacks from an earlier collection do nothing
  let markTimer = null;
  const W = 110;
  const draw = () => {
    const pos = (id) => HEAP.objs[id];
    // Leave from the side facing the target; for objects in the same column, go bottom to top.
    const ends = (a, b) => (a[0] === b[0] ? [a[0] + 40, a[1] + (b[1] > a[1] ? 36 : 0), b[0] + 40, b[1] + (b[1] > a[1] ? 0 : 36)] : [a[0] + (b[0] > a[0] ? 80 : 0), a[1] + 18, b[0] + (b[0] > a[0] ? 0 : 80), b[1] + 18]);
    const line = (key, x1, y1, x2, y2, live, label = key) => `<line class="ref ${cut.has(key) ? "cut" : ""} ${live ? "live" : ""}" x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}" marker-end="url(#gh)"/><line class="hit" data-k="${key}" tabindex="0" role="button" aria-pressed="${cut.has(key)}" aria-label="Cut the reference ${label}" x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}"/>`;
    // When two objects point at each other, shift each arrow sideways so both can be clicked.
    const shifted = (a, b) => {
      const e = ends(pos(a), pos(b));
      if (!HEAP.refs.some(([x, y]) => x === b && y === a)) return e;
      const d = a < b ? -8 : 8;
      return pos(a)[0] === pos(b)[0] ? [e[0] + d, e[1], e[2] + d, e[3]] : [e[0], e[1] + d, e[2], e[3] + d];
    };
    body.innerHTML = `<svg class="dia gc" viewBox="0 -14 660 290"><defs><marker id="gh" viewBox="0 0 10 10" refX="10" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0L10 5L0 10z" style="fill:var(--fg-3)"/></marker></defs>
      <text x="75" y="-2" style="fill:var(--fg-3)">roots</text><text x="420" y="-2" style="fill:var(--fg-3)">heap objects</text>
      ${HEAP.roots.map((r) => (gone.has(r.to) ? "" : line(r.id, r.x + W, r.y + 18, pos(r.to)[0], pos(r.to)[1] + 18, marked.has(r.to) && !cut.has(r.id), `from ${r.label} to ${r.to}`))).join("")}
      ${HEAP.refs.map(([a, b]) => (gone.has(a) || gone.has(b) ? "" : line(`${a}${b}`, ...shifted(a, b), marked.has(a) && marked.has(b) && !cut.has(`${a}${b}`), `from ${a} to ${b}`))).join("")}
      ${HEAP.roots.map((r) => `<g class="root ${cut.has(r.id) ? "cut" : ""}"><rect x="${r.x}" y="${r.y}" width="${W}" height="36" rx="4"/><text x="${r.x + W / 2}" y="${r.y + 18}">${r.label}</text></g>`).join("")}
      ${Object.entries(HEAP.objs).map(([id, [x, y]]) => `<g class="obj ${marked.has(id) ? "marked" : ""} ${phase === "swept" && !marked.has(id) ? "dead" : ""} ${gone.has(id) ? "gone" : ""}"><rect x="${x}" y="${y}" width="80" height="36" rx="8"/><text x="${x + 40}" y="${y + 18}">${id}</text></g>`).join("")}</svg>`;
  };
  const say = (h) => (note.innerHTML = h);
  const reset = () => (run++, clearInterval(markTimer), timers.delete(markTimer), (cut = new Set()), (marked = new Set()), (gone = new Set()), (phase = "idle"), draw(), say("<b>Click any arrow to cut it</b> (set a field to null, or let a local go out of scope). Then press Collect and predict which objects survive. Look at H and I: they point at each other."));
  body.onclick = (e) => {
    const k = e.target.dataset?.k;
    if (!k || phase !== "idle") return;
    cut.has(k) ? cut.delete(k) : cut.add(k);
    draw();
    if (e.type === "keydown") body.querySelector(`[data-k="${k}"]`)?.focus();
  };
  body.onkeydown = (e) => {
    if ((e.key === "Enter" || e.key === " ") && e.target.dataset?.k) e.preventDefault(), body.onclick(e);
  };
  ctl.onclick = (e) => {
    const a = e.target.dataset.a;
    if (a === "reset") return reset();
    if (a !== "go" || phase !== "idle") return;
    phase = "marking";
    let frontier = HEAP.roots.filter((r) => !cut.has(r.id)).map((r) => r.to);
    say("<b>Mark.</b> Start from the roots and follow every reference. Everything reached is alive.");
    const mine = run;
    const t = (markTimer = setInterval(() => {
      frontier = frontier.filter((id) => !marked.has(id));
      if (!frontier.length) {
        clearInterval(t);
        timers.delete(t);
        phase = "swept";
        const dead = Object.keys(HEAP.objs).filter((id) => !marked.has(id) && !gone.has(id));
        draw();
        say(`<b>Sweep.</b> ${dead.length ? `${dead.join(", ")} ${dead.length === 1 ? "was" : "were"} never reached, so the memory is reclaimed.` : "Everything was reachable, so nothing is freed."} ${dead.includes("H") && dead.includes("I") ? "H and I still point at each other, which would fool reference counting, but a tracing collector never visits them." : ""} Press Reset to try another cut.`);
        setTimeout(() => mine === run && (dead.forEach((d) => gone.add(d)), draw()), 900);
        return;
      }
      frontier.forEach((id) => marked.add(id));
      frontier = HEAP.refs.filter(([a, b]) => frontier.includes(a) && !cut.has(`${a}${b}`)).map(([, b]) => b);
      draw();
    }, 650));
    timers.add(t);
  };
  reset();
};

// ---------------------------------------------------------------- SIMD scan
WIDGETS.simd = (el) => {
  const { body, note, head } = shell(el, "Find a byte: one at a time against sixteen at a time");
  const ctl = document.createElement("div");
  ctl.className = "w-row";
  ctl.innerHTML = `<button class="btn primary" data-a="run">Run</button>`;
  head.append(ctl);
  body.innerHTML = `<div class="w-row"><span class="w-label">haystack</span><input class="w-input hay" style="flex:1" maxlength="64" value="the quick brown fox jumps over a lazy dog and stops"><span class="w-label">needle</span><input class="w-input ndl" style="width:52px" maxlength="1" value="z"></div>
    <div class="w-label" style="margin-top:14px">Scalar loop · <span class="sc">0</span> compare instructions</div><div class="cells a"></div>
    <div class="w-label">SIMD loop · <span class="vc">0</span> compare instructions</div><div class="cells b"></div><div class="mask w-label"></div>`;
  const q = (s) => body.querySelector(s);
  let timer;
  const setup = () => {
    clearInterval(timer);
    // One cell is one byte, so keep to printable ASCII: anything else is shown and searched as "?".
    const hay = q(".hay").value.replace(/[^\x20-\x7e]/g, "?").padEnd(48, " ").slice(0, 64);
    const cells = [...hay].map((c) => `<div class="cell">${esc(c === " " ? "␣" : c)}</div>`).join("");
    q(".a").innerHTML = cells;
    q(".b").innerHTML = cells;
    q(".sc").textContent = q(".vc").textContent = "0";
    q(".mask").textContent = "";
    note.innerHTML = "<b>Press Run.</b> Both loops look for the needle. The scalar loop loads one byte per step. The SIMD loop loads 16 bytes into one 128-bit register and compares all of them with a single instruction.";
    return hay;
  };
  const run = () => {
    const hay = setup();
    const needle = (q(".ndl").value || "z").replace(/[^\x20-\x7e]/g, "?")[0];
    const target = hay.indexOf(needle);
    const A = q(".a").children;
    const B = q(".b").children;
    let si = 0;
    let vi = 0;
    let sDone = false;
    let vDone = false;
    timer = setInterval(() => {
      if (!sDone) {
        if (si > 0) A[si - 1].className = "cell seen";
        if (si >= hay.length) sDone = true;
        else {
          A[si].className = hay[si] === needle ? "cell hit" : "cell cur";
          q(".sc").textContent = si + 1;
          if (hay[si] === needle) sDone = true;
          si++;
        }
      }
      if (!vDone && si % 4 === 1) {
        for (let k = Math.max(0, vi - 16); k < Math.min(vi, hay.length); k++) B[k].className = "cell seen";
        if (vi >= hay.length) vDone = true;
        else {
          const chunk = hay.slice(vi, vi + 16);
          const bits = [...chunk].map((c) => (c === needle ? 1 : 0));
          for (let k = 0; k < chunk.length; k++) B[vi + k].className = bits[k] ? "cell hit" : "cell cur";
          q(".vc").textContent = vi / 16 + 1;
          const tz = bits.indexOf(1);
          q(".mask").innerHTML = `mask for this chunk: <span class="bits">${bits.join("")}</span>${tz >= 0 ? ` → first set bit at ${tz}, so the match is at ${vi} + ${tz} = ${vi + tz}` : " → all zero, skip 16 bytes"}`;
          if (tz >= 0) vDone = true;
          vi += 16;
        }
      }
      if (sDone && vDone) {
        clearInterval(timer);
        timers.delete(timer);
        note.innerHTML = target < 0 ? `<b>No match.</b> The scalar loop needed ${hay.length} compares; the SIMD loop needed ${Math.ceil(hay.length / 16)}.` : `<b>Found at index ${target}.</b> Scalar: ${target + 1} compares. SIMD: ${Math.floor(target / 16) + 1}, then one "count trailing zeros" on the mask to find the exact position.`;
      }
    }, 110);
    timers.add(timer);
  };
  ctl.onclick = (e) => e.target.dataset.a && run();
  q(".hay").oninput = setup;
  q(".ndl").oninput = setup;
  setup();
};

// ---------------------------------------------------------------- torn read
// One 16-byte slot, a writer and a reader on different threads. The reader chooses the interleaving.
WIDGETS.tear = (el) => {
  const { body, note, head } = shell(el, "Two threads, one 16-byte slot: you pick the interleaving");
  const tabs = document.createElement("div");
  tabs.className = "tabs";
  tabs.innerHTML = `<button data-m="split">Two 8-byte operations</button><button data-m="atomic">One 128-bit atomic operation</button>`;
  head.append(tabs);
  const OLD = { tag: "int", payload: "42" };
  const NEW = { tag: "string", payload: "0x7f30" };
  let mode = "split";
  let w = 0; // halves the writer has stored
  let r = 0; // halves the reader has loaded
  let seen = {};
  const draw = () => {
    tabs.querySelectorAll("button").forEach((b) => b.classList.toggle("on", b.dataset.m === mode));
    const slot = { tag: w >= 1 ? NEW.tag : OLD.tag, payload: w >= 2 ? NEW.payload : OLD.payload };
    const steps = mode === "split" ? 2 : 1;
    const wDone = w >= 2;
    const rDone = r >= 2;
    const wLabel = mode === "atomic" ? "store both halves" : w === 0 ? "store header (tag)" : "store payload";
    const rLabel = mode === "atomic" ? "load both halves" : r === 0 ? "load header (tag)" : "load payload";
    body.innerHTML = `<div class="tear">
      <div class="col"><h6>Writer thread</h6><div class="mono">obj.field = "hello"</div><button class="btn primary" data-a="w" ${wDone ? "disabled" : ""}>${wDone ? "done" : wLabel}</button></div>
      <div class="col"><h6>obj.field in memory (16 bytes)</h6><div class="slot"><div class="${w >= 1 ? "neu" : ""}"><small>header</small>${slot.tag}</div><div class="${w >= 2 ? "neu" : ""}"><small>payload</small>${slot.payload}</div></div>
        <div class="w-label" style="margin-top:8px">was: int 42 · becoming: string at 0x7f30</div></div>
      <div class="col"><h6>Reader thread</h6><div class="mono">let x = obj.field</div><div class="slot"><div class="${seen.tag ? "got" : ""}"><small>header</small>${seen.tag || "·"}</div><div class="${seen.payload ? "got" : ""}"><small>payload</small>${seen.payload || "·"}</div></div><button class="btn primary" data-a="r" ${rDone ? "disabled" : ""}>${rDone ? "done" : rLabel}</button></div></div>
      <div class="w-row" style="margin-top:12px"><button class="btn" data-a="reset">Reset</button></div>`;
    if (!rDone) {
      note.innerHTML = mode === "split"
        ? `<b>Try to break it.</b> Press the writer's button once, then let the reader take both halves. Each thread needs ${steps} steps, and the operating system can pause either one between them.`
        : `<b>Now there is no "between".</b> Each thread has a single step. Whatever order you press the buttons in, the reader gets a matching pair.`;
      return;
    }
    const k = `${seen.tag}/${seen.payload}`;
    note.innerHTML = {
      "int/42": `<b>Consistent.</b> The reader saw the old value, <code>int 42</code>. That is a correct answer: the read happened before the write.`,
      "string/0x7f30": `<b>Consistent.</b> The reader saw the new value, a string at <code>0x7f30</code>. Also correct: the read happened after the write.`,
      "string/42": `<b>Torn read.</b> The reader got the new header with the old payload: "a string located at address 42". The next instruction follows that pointer and the process crashes, or worse, reads whatever is there. No line of BAML code is wrong; the bug exists only in this interleaving.`,
      "int/0x7f30": `<b>Torn read.</b> The reader got the old header with the new payload: "the integer 0x7f30". A pointer is now being used as a number, and the program silently computes garbage.`,
    }[k];
  };
  body.onclick = (e) => {
    const a = e.target.dataset.a;
    if (!a) return;
    const n = mode === "atomic" ? 2 : 1;
    if (a === "reset") (w = 0), (r = 0), (seen = {});
    else if (a === "w") w += n;
    else if (a === "r") {
      const slot = { tag: w >= 1 ? NEW.tag : OLD.tag, payload: w >= 2 ? NEW.payload : OLD.payload };
      if (mode === "atomic") seen = { ...slot };
      else if (r === 0) seen.tag = slot.tag;
      else seen.payload = slot.payload;
      r += n;
    }
    draw();
  };
  tabs.onclick = (e) => e.target.dataset.m && ((mode = e.target.dataset.m), (w = 0), (r = 0), (seen = {}), draw());
  draw();
};

registerAnimated(WIDGETS, { shell, stepper, timers });
registerMachine(WIDGETS, { shell, stepper, timers });
registerPlayer(WIDGETS, { shell, stepper, timers });
