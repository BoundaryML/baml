import { instantiate } from "./dist/playground.mjs";

const PRESETS = [
  {
    id: "hello",
    label: "1. Classes, Loops & Stdout",
    entry: "main",
    args: '{"name": "Browser"}',
    code: `class Greeting {
  message: string,
  squares: int[],
  sum: int,
}

function main(name: string) -> Greeting {
  baml.io.println("Hello from dynamically compiled BAML inside WebAssembly!");
  own squares: int[] = [];
  own sum = 0;
  for (own i = 1; i <= 5; i += 1) {
    let sq = i * i;
    squares.push(sq);
    sum += sq;
  }
  baml.io.println(\`Computed \${squares.length()} squares, sum = \${sum}\`);
  Greeting {
    message: \`Hello, \${name}!\`,
    squares: own squares,
    sum: sum,
  }
}
`,
  },
  {
    id: "host-mount",
    label: "2. Call Host Package (host.*)",
    entry: "main",
    args: '{"n": 21}',
    code: `class Report {
  host_info: host.HostInfo,
  doubled: int,
}

function main(n: int) -> Report {
  own info = host.info();
  let doubled = host.double(n);
  baml.io.println(\`Called host.double(\${n}) => \${doubled}\`);
  Report {
    host_info: own info,
    doubled: doubled,
  }
}
`,
  },
  {
    id: "json-decode",
    label: "3. JSON Decode & Pattern Match",
    entry: "main",
    args: "{}",
    code: `class User {
  name: string,
  score: int,
}

function main() -> map<string, string> {
  let raw = "[{\\"name\\":\\"Ada\\",\\"score\\":98},{\\"name\\":\\"Grace\\",\\"score\\":100}]";
  let users: User[] = baml.json.decode<User[]>(raw) catch (e) {
    _ => [],
  };
  own grades: map<string, string> = {};
  for (own i = 0; i < users.length(); i += 1) {
    borrow u = users[i];
    grades[u.name] = if (u.score >= 99) { "S+" } else { "A" };
  }
  grades
}
`,
  },
  {
    id: "async-sleep",
    label: "4. Async Timer (Non-blocking Scheduler)",
    entry: "main",
    args: "{}",
    code: `function main() -> string {
  baml.io.println("Step 1: yielding to browser event loop for 150ms...");
  baml.sys.sleep(baml.time.Duration.from_milliseconds(150));
  baml.io.println("Step 2: resumed cleanly!");
  "async sleep completed in browser wasm"
}
`,
  },
  {
    id: "compile-error",
    label: "5. Structured Compile Diagnostics",
    entry: "main",
    args: "{}",
    code: `function main() -> int {
  // Intentional type mismatch to demonstrate CompilationError diagnostics
  let x: int = "not an integer";
  x + 1
}
`,
  },
];

const statusDot = document.getElementById("status-dot");
const statusText = document.getElementById("status-text");
const presetSelect = document.getElementById("preset-select");
const entryInput = document.getElementById("entry-input");
const argsInput = document.getElementById("args-input");
const runBtn = document.getElementById("run-btn");
const editor = document.getElementById("editor");
const outputBody = document.getElementById("output-body");
const timingMeta = document.getElementById("timing-meta");

const decoder = new TextDecoder();
let runtime = null;
let stdoutChunks = [];
let stderrChunks = [];

function setStatus(state, text) {
  statusDot.className = "dot" + (state ? " " + state : "");
  statusText.textContent = text;
}

function byteOffsetToLineCol(source, byteOffset) {
  const bytes = new TextEncoder().encode(source);
  const clamped = Math.max(0, Math.min(byteOffset ?? 0, bytes.length));
  const prefix = new TextDecoder().decode(bytes.subarray(0, clamped));
  const lines = prefix.split("\n");
  return { line: lines.length, col: lines[lines.length - 1].length + 1 };
}

function escapeHtml(s) {
  return String(s)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
}

function renderCard(title, badgeHtml, bodyHtml) {
  const card = document.createElement("div");
  card.className = "card";
  card.innerHTML = `<div class="card-title"><span>${title}</span>${badgeHtml}</div>${bodyHtml}`;
  return card;
}

function renderResult(res, elapsedMs, stdoutText, stderrText, source) {
  outputBody.innerHTML = "";
  timingMeta.textContent = `${elapsedMs.toFixed(1)} ms`;

  if (res.ok) {
    const typeLabel = res.return_type ? `<code>${escapeHtml(res.return_type)}</code>` : "";
    outputBody.appendChild(
      renderCard(
        "Return Value",
        `<span class="badge-ok">OK ${typeLabel}</span>`,
        `<pre>${escapeHtml(res.value_json ?? "null")}</pre>`,
      ),
    );
  } else {
    outputBody.appendChild(
      renderCard(
        `Error (${escapeHtml(res.stage)})`,
        `<span class="badge-err">FAILED</span>`,
        `<pre>${escapeHtml(res.error_message ?? "Unknown error")}</pre>`,
      ),
    );
  }

  if (Array.isArray(res.diagnostics) && res.diagnostics.length > 0) {
    const listHtml = res.diagnostics
      .map((d) => {
        let loc = d.file ?? "user.baml";
        if (d.span_start != null) {
          const pos = byteOffsetToLineCol(source, d.span_start);
          loc += `:${pos.line}:${pos.col}`;
        }
        return `<div class="diag">
          <div class="diag-head">[${escapeHtml(d.code)}] ${escapeHtml(d.headline || d.message)}</div>
          <div class="diag-meta">phase=${escapeHtml(d.phase ?? "n/a")} · severity=${escapeHtml(d.severity)} · ${escapeHtml(loc)}</div>
          ${d.primary_label ? `<div class="diag-label">↳ ${escapeHtml(d.primary_label)}</div>` : ""}
        </div>`;
      })
      .join("");
    outputBody.appendChild(
      renderCard(
        `Compiler Diagnostics (${res.diagnostics.length})`,
        `<span class="badge-err">reflect.errors.CompilationError</span>`,
        `<div>${listHtml}</div>`,
      ),
    );
  }

  if (stdoutText || stderrText) {
    let text = "";
    if (stdoutText) text += stdoutText;
    if (stderrText) text += (text ? "\n--- stderr ---\n" : "") + stderrText;
    outputBody.appendChild(
      renderCard("Stdout / Stderr", "", `<pre>${escapeHtml(text)}</pre>`),
    );
  }

  if (Array.isArray(res.functions) && res.functions.length > 0) {
    const card = renderCard(
      `Reflected Functions (${res.functions.length})`,
      `<span class="hint">click to select</span>`,
      `<ul class="fn-list"></ul>`,
    );
    const ul = card.querySelector("ul");
    for (const fn of res.functions) {
      const li = document.createElement("li");
      li.innerHTML = `<span class="fn-name">${escapeHtml(fn.name)}</span><span class="fn-sig">${escapeHtml(fn.signature)}</span>`;
      li.addEventListener("click", () => {
        entryInput.value = fn.name.replace(/^root\./, "");
      });
      ul.appendChild(li);
    }
    outputBody.appendChild(card);
  }
}

function renderFatal(err) {
  outputBody.innerHTML = "";
  const msg = err?.stack || err?.message || String(err);
  outputBody.appendChild(
    renderCard(
      "Runtime / Host Error",
      `<span class="badge-err">FATAL</span>`,
      `<pre>${escapeHtml(msg)}</pre>`,
    ),
  );
}

for (const p of PRESETS) {
  const opt = document.createElement("option");
  opt.value = p.id;
  opt.textContent = p.label;
  presetSelect.appendChild(opt);
}

function applyPreset(id) {
  const p = PRESETS.find((x) => x.id === id) ?? PRESETS[0];
  presetSelect.value = p.id;
  editor.value = p.code;
  entryInput.value = p.entry;
  argsInput.value = p.args;
}

presetSelect.addEventListener("change", () => applyPreset(presetSelect.value));
applyPreset(PRESETS[0].id);

async function runCode() {
  if (!runtime || runBtn.disabled) return;
  runBtn.disabled = true;
  stdoutChunks = [];
  stderrChunks = [];
  const source = editor.value;
  const entry = entryInput.value.trim() || "main";
  const argsJson = argsInput.value.trim() || "{}";
  const t0 = performance.now();
  try {
    const res = await runtime.call("eval_baml", {
      source,
      entry,
      args_json: argsJson,
    });
    const elapsed = performance.now() - t0;
    const stdoutText = stdoutChunks.join("");
    const stderrText = stderrChunks.join("");
    renderResult(res, elapsed, stdoutText, stderrText, source);
  } catch (err) {
    renderFatal(err);
  } finally {
    runBtn.disabled = false;
  }
}

runBtn.addEventListener("click", runCode);
editor.addEventListener("keydown", (e) => {
  if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
    e.preventDefault();
    runCode();
  }
});

async function boot() {
  const t0 = performance.now();
  try {
    runtime = await instantiate({
      stdout(bytes) {
        stdoutChunks.push(decoder.decode(bytes, { stream: true }));
      },
      stderr(bytes) {
        stderrChunks.push(decoder.decode(bytes, { stream: true }));
      },
    });
    const bootMs = performance.now() - t0;
    setStatus("ready", `Wasm ready (${bootMs.toFixed(0)} ms)`);
    runBtn.disabled = false;
    await runCode();
  } catch (err) {
    setStatus("error", "Wasm boot failed");
    renderFatal(err);
    console.error("Wasm boot failed:", err);
  }
}

boot();
