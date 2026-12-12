// Widgets built around motion: a race, tokens moving between queues, a loop that keeps running.
import { esc, highlight } from "./h.js";

export function registerAnimated(WIDGETS, { shell, stepper, timers }) {
  const every = (ms, fn) => {
    const t = setInterval(fn, ms);
    timers.add(t);
    return t;
  };
  const stop = (t) => (clearInterval(t), timers.delete(t));
  const controls = (head, html) => {
    const box = document.createElement("div");
    box.className = "w-row";
    box.innerHTML = html;
    head.append(box);
    return box;
  };

  // -------------------------------------------------------------- run-mode race
  // Illustrative speeds: the interpreter does 1 unit of work per tick, compiled code does 6.
  WIDGETS.modes = (el) => {
    const { body, note, head } = shell(el, "A race: the same program, run three ways");
    const ctl = controls(head, `<label class="w-label">workload <select><option value="30">short script</option><option value="240" selected>long-running service</option></select></label><button class="btn primary" data-a="run">Run</button>`);
    const LANES = [
      ["vm", "Interpreter", "decodes and dispatches every operation"],
      ["jit", "JIT", "interprets first, compiles hot code while running"],
      ["aot", "AOT", "was compiled before it shipped"],
    ];
    body.innerHTML = `<div class="race">${LANES.map(([id, name, sub]) => `<div class="lane" data-l="${id}"><div class="lane-name"><b>${name}</b><small>${sub}</small></div><div class="track"><div class="fill"></div></div><div class="lane-state">waiting</div></div>`).join("")}</div>`;
    const WARM = 22; // ticks the JIT spends interpreting and compiling before fast code is ready
    let timer = null;
    const say = (h) => (note.innerHTML = h);
    say("<b>Press Run.</b> Each bar is work completed. Try both workloads: the answer to \"which is fastest\" depends on how long the program lives.");
    const run = () => {
      stop(timer);
      const work = Number(ctl.querySelector("select").value);
      const done = { vm: 0, jit: 0, aot: 0 };
      const at = {};
      let t = 0;
      timer = every(35, () => {
        t++;
        const speed = { vm: 1, jit: t <= WARM ? 1 : 6, aot: 6 };
        const state = {
          vm: "interpreting",
          jit: t <= 12 ? "interpreting, counting hot loops" : t <= WARM ? "interpreting + compiling the hot loop" : "running compiled code",
          aot: "running compiled code",
        };
        for (const [id] of LANES) {
          const lane = body.querySelector(`[data-l=${id}]`);
          if (at[id] == null) {
            done[id] = Math.min(work, done[id] + speed[id]);
            if (done[id] >= work) at[id] = t;
          }
          lane.querySelector(".fill").style.width = `${(done[id] / work) * 100}%`;
          lane.querySelector(".fill").className = `fill ${id === "jit" && t > 12 && t <= WARM && at[id] == null ? "warm" : ""} ${at[id] != null ? "end" : ""}`;
          lane.querySelector(".lane-state").textContent = at[id] != null ? `finished at t = ${at[id]}` : state[id];
        }
        if (LANES.every(([id]) => at[id] != null)) {
          stop(timer);
          say(work < 100
            ? `<b>Short program.</b> The JIT finished at t = ${at.jit}, barely ahead of the interpreter (t = ${at.vm}): it spent most of the run warming up, and the program ended before the compiled code could pay that back. AOT (t = ${at.aot}) paid the compile cost on the build machine, so it is fast from the first instruction. This is why command-line tools and serverless functions favour AOT.`
            : `<b>Long program.</b> The JIT (t = ${at.jit}) ends close to AOT (t = ${at.aot}): the warm-up is a fixed cost that disappears into a long run. The interpreter (t = ${at.vm}) pays the per-operation overhead for ever. The speeds here are illustrative; the shape is the point.`);
        }
      });
    };
    ctl.onclick = (e) => {
      if (e.target.dataset.a === "run") run(); // no return value: returning false would cancel the click
    };
  };

  // -------------------------------------------------------------- work stealing
  WIDGETS.sched = (el) => {
    const { body, note, head } = shell(el, "Work stealing: three workers, one burst of tasks");
    const ctl = controls(head, `<label class="w-label"><input type="checkbox" checked> idle workers steal</label><button class="btn primary" data-a="run">Spawn 8 tasks on worker 0</button>`);
    body.innerHTML = `<div class="sched">${[0, 1, 2].map((w) => `<div class="wk" style="left:calc(${w} * 33.333% + 6px)"><h6>worker ${w} · <span data-st="${w}">idle</span></h6><div class="cpu">on the CPU</div><div class="dq">run queue<br>↑ thieves take the oldest<br>↓ owner takes the newest</div></div>`).join("")}
      <div class="io"><h6>parked: waiting on the network (netpoll)</h6></div><div class="toks"></div></div>`;
    const toks = body.querySelector(".toks");
    const WORK = [3, 2, 4, 2, 3, 2, 4, 3];
    let tasks = [];
    let timer = null;
    const say = (h) => (note.innerHTML = h);
    say("<b>Press the button.</b> A task on worker 0 spawns eight children, and they all land on worker 0's own queue. Watch what the other two workers do. Then untick the box and run it again.");
    const place = () => {
      const io = tasks.filter((t) => t.state === "io");
      for (const t of tasks) {
        const n = t.el;
        const inIo = t.state === "io";
        const top = t.state === "run" || t.state === "done" ? 34 : inIo ? 394 : 82 + t.k * 28;
        n.style.top = `${top}px`;
        n.style.left = inIo ? `calc(${io.indexOf(t)} * 25% + 14px)` : `calc(${t.w} * 33.333% + 14px)`;
        n.style.width = inIo ? "calc(25% - 28px)" : "calc(33.333% - 28px)";
        n.className = `tok ${t.state} ${t.stolen ? "stolen" : ""}`;
        n.innerHTML = `<b>T${t.id}</b><i style="width:${(t.left / t.work) * 100}%"></i>`;
      }
    };
    const run = () => {
      stop(timer);
      const steal = ctl.querySelector("input").checked;
      toks.innerHTML = "";
      tasks = WORK.map((work, i) => {
        const n = document.createElement("div");
        toks.append(n);
        return { id: i + 1, work, left: work, io: i === 2 || i === 5, state: "q", w: 0, k: i, el: n };
      });
      const queues = [tasks.slice(), [], []];
      const running = [null, null, null];
      let ticks = 0;
      let steals = 0;
      const reindex = () => queues.forEach((q, w) => q.forEach((t, k) => ((t.w = w), (t.k = k))));
      place();
      say(steal ? "<b>Running.</b> Each worker takes from the bottom of its own queue. A worker with nothing to do takes from the top of someone else's." : "<b>Running without stealing.</b> Workers 1 and 2 have empty queues and nothing tells them about the work next door.");
      timer = every(650, () => {
        ticks++;
        for (const t of tasks) {
          if (t.state === "io" && --t.wait === 0) (t.state = "q"), queues[t.w].push(t); // the response arrived: runnable again
        }
        for (let w = 0; w < 3; w++) {
          const cur = running[w];
          let st = "running";
          if (cur) {
            cur.left--;
            if (cur.left === 0) (cur.state = "done"), (running[w] = null);
            else if (cur.io && cur.left === cur.work - 1) (cur.state = "io"), (cur.io = false), (cur.wait = 3), (cur.w = w), (running[w] = null), (st = "task parked");
          } else if (queues[w].length) {
            running[w] = queues[w].pop();
          } else {
            const victim = steal ? queues.map((q, i) => [q.length, i]).sort((a, b) => b[0] - a[0])[0] : [0];
            if (victim[0] > 0) (running[w] = queues[victim[1]].shift()), (running[w].stolen = true), steals++, (st = `stole from worker ${victim[1]}`);
            else st = "idle";
          }
          if (running[w]) (running[w].state = "run"), (running[w].w = w);
          body.querySelector(`[data-st="${w}"]`).textContent = st;
        }
        reindex();
        place();
        if (tasks.every((t) => t.state === "done")) {
          stop(timer);
          [0, 1, 2].forEach((w) => (body.querySelector(`[data-st="${w}"]`).textContent = "idle"));
          say(steal
            ? `<b>Done in ${ticks} ticks, with ${steals} steals.</b> Nobody assigned work to workers 1 and 2; they went looking for it. Stolen tasks are outlined. Thieves take the oldest task and the owner takes the newest, so the two ends of a queue are rarely touched at the same moment. T3 and T6 parked on I/O: they left the CPU entirely, and their worker ran something else meanwhile.`
            : `<b>Done in ${ticks} ticks, with two workers idle the whole time.</b> Per-worker queues are fast because they need no shared lock, and stealing is what stops that from wasting cores. Tick the box and run it again.`);
        }
      });
    };
    ctl.onclick = (e) => {
      if (e.target.dataset.a === "run") run(); // no return value: returning false would cancel the click
    };
  };

  // -------------------------------------------------------------- safepoint poll
  WIDGETS.safepoint = (el) => {
    const { body, note, head } = shell(el, "A hot loop, the pinned register, and a stop request");
    const ctl = controls(head, `<button class="btn" data-a="pause">Pause</button><button class="btn primary" data-a="ask">Runtime: ask this task to stop</button>`);
    const LINES = ["loop:", "    total = total + i", "    i = i + 1", "    limit = load [x21 + stack_limit]    ; poll", "    if top bit of limit is set: goto slow", "    goto loop", "slow:", "    call into the runtime               ; safepoint"];
    const NORMAL = "0x16f5c0000";
    const STOP = "0xffffffffffffffff";
    let pc = 1;
    let i = 0;
    let total = 0;
    let limit = NORMAL; // the Worker field
    let sampled = NORMAL; // what the last poll loaded into a register
    let asked = -1; // instructions executed since the request, -1 when there is none
    let parked = 0;
    let timer = null;
    const draw = () => {
      body.innerHTML = `<div class="split" style="grid-template-columns:minmax(0,1.5fr) minmax(0,1fr)">
        <div class="panel"><h6>Generated code (simplified)</h6><ol class="lines">${LINES.map((l, n) => `<li class="${n === pc ? "on" : ""}">${highlight(l)}</li>`).join("")}</ol></div>
        <div class="panel"><h6>Registers</h6><div class="kv"><span>x21 (pinned)</span><span class="ptr">→ Worker</span><span>sp</span><span>0x16f5ff3a0</span><span>i</span><span>${i}</span><span>total</span><span>${total}</span></div>
          <h6 style="margin-top:12px">Worker (runtime state for this thread)</h6><div class="kv"><span>alloc_cursor</span><span>0x104a81c0</span><span>has_exception</span><span>0</span><span>stack_limit</span><span class="${limit === STOP ? "hot" : pc === 3 ? "chg" : ""}">${limit}</span></div>
          <div class="sp-state ${parked ? "parked" : ""}">${parked ? "in the runtime: task stopped" : "running generated code"}</div></div></div>`;
    };
    const say = (h) => (note.innerHTML = h);
    const idle = () => say("<b>The loop never calls anything.</b> Once per iteration it loads one field through the pinned register and compares. That is the whole cost of being interruptible. Press the button to make the runtime want this task to stop.");
    const tick = () => {
      if (parked) {
        if (--parked === 0) (limit = NORMAL), (sampled = NORMAL), (pc = 1), (asked = -1), idle();
        return draw();
      }
      if (asked >= 0) asked++;
      if (pc === 1) total += i;
      if (pc === 2) i++;
      if (pc === 3) sampled = limit;
      if (pc === 4 && sampled === STOP) pc = 7;
      else if (pc === 7) {
        parked = 7;
        say(`<b>Stopped, ${asked} instructions after the request.</b> The task is now paused at a place the compiler chose, so a stack map exists for it and the collector knows exactly which slots hold references. The runtime can collect, or run another task, then put the limit back and return.`);
      } else pc = pc === 5 ? 1 : pc + 1;
      draw();
    };
    const start = () => ((timer = every(330, tick)), (ctl.querySelector("[data-a=pause]").textContent = "Pause"));
    ctl.onclick = (e) => {
      const a = e.target.dataset.a;
      if (a === "pause") {
        if (timer) stop(timer), (timer = null), (e.target.textContent = "Resume");
        else start();
      } else if (a === "ask" && asked < 0 && !parked) {
        limit = STOP;
        asked = 0;
        say("<b>The runtime wrote an impossible value into <code>stack_limit</code>.</b> It did not touch the task. The loop keeps running until its next poll, where the comparison fails.");
        draw();
      }
    };
    draw();
    idle();
    start();
  };

  // -------------------------------------------------------------- MIR linker renumbering
  WIDGETS.renumber = (el) => {
    const { body, note, head } = shell(el, "Linking two packages into one ID space");
    // [package, local id, name, body before, body after, step at which the body changes]
    const FNS = [
      ["a", 0, "a.main", `call fn#1; call import#0 "b.parse"`, "call fn#1; call fn#3", 3],
      ["a", 1, "a.helper", "call fn#2", "call fn#2", 9],
      ["a", 2, "a.fmt", "(no calls)", "(no calls)", 9],
      ["b", 0, "b.parse", "call fn#1", "call fn#4", 2],
      ["b", 1, "b.lex", "(no calls)", "(no calls)", 9],
    ];
    const NOTES = [
      "<b>Two compiled packages.</b> Each numbers its functions from 0. <code>b.parse</code> calls its neighbour as <code>fn#1</code>; <code>a.main</code> can only name <code>b.parse</code> as an import, because it was compiled without knowing where B's functions would end up.",
      "<b>Plan.</b> The linker lays the packages end to end and gives each an offset into one global table: A starts at 0, B starts at 3 because A has three functions.",
      "<b>Relocate B.</b> Every ID inside B is shifted by B's offset. The functions get new numbers, and so does every reference in their bodies: <code>fn#1</code> becomes <code>fn#4</code>.",
      "<b>Resolve imports.</b> The import <code>b.parse</code> is looked up by name and replaced with its global number. It is now an ordinary direct call.",
      "<b>One program.</b> A single table where every number means one thing. This is what the optimiser and the code generator receive, and why inlining can now cross the package boundary.",
    ];
    body.innerHTML = `<div class="rn"><h6 data-h="a">a.bcu</h6><h6 data-h="b">b.bcu</h6><h6 data-h="all">LinkedMirProgram</h6>${FNS.map(() => `<div class="rn-row"></div>`).join("")}</div>`;
    const rows = [...body.querySelectorAll(".rn-row")];
    const hs = Object.fromEntries([...body.querySelectorAll("h6")].map((h) => [h.dataset.h, h]));
    stepper(head, () => NOTES.length, (s) => {
      FNS.forEach(([pkg, id, name, before, after, at], n) => {
        const gid = pkg === "a" ? id : id + 3;
        const shown = pkg === "b" && s >= 2 ? gid : id;
        const merged = s === 4;
        rows[n].style.left = merged ? "25%" : pkg === "a" ? "0%" : "52%";
        rows[n].style.top = `${26 + (merged ? gid : id) * 36}px`;
        rows[n].className = `rn-row ${pkg} ${(s === 2 && pkg === "b") || s === at ? "chg" : ""}`;
        rows[n].innerHTML = `<b>fn#${shown}</b><span>${esc(name)}</span><code>${esc(s >= at ? after : before)}</code>`;
      });
      hs.a.style.opacity = hs.b.style.opacity = s === 4 ? 0 : 1;
      hs.all.style.opacity = s === 4 ? 1 : 0;
      hs.a.textContent = s >= 1 ? "a.bcu · offset 0" : "a.bcu";
      hs.b.textContent = s >= 1 ? "b.bcu · offset 3" : "b.bcu";
      note.innerHTML = NOTES[s];
    }, { interval: 2400 });
  };

  // -------------------------------------------------------------- name resolution and inference
  WIDGETS.infer = (el) => {
    const { body, note, head } = shell(el, "Resolving names and inferring types, one fact at a time");
    const CODE = ["function area(w: int, h: int) -> int {", "    let double = w * 2;", "    let big = double > 10;", `    if (big) { h } else { "none" }`, "}"];
    // [line in focus, badge added to that line, badge kind, caption]
    const STEPS = [
      [0, "w: int, h: int, returns int", "ty", "<b>Start from what was written down.</b> The signature is the only place the author stated types. Everything else is worked out."],
      [1, "w → parameter 1", "ref", "<b>Resolve names (HIR).</b> What is <code>w</code> on line 2? The compiler searches the enclosing scopes outwards: this block, then the function's parameters. It finds the parameter. From now on this <code>w</code> is a reference to that declaration, not a string."],
      [1, "double: int", "ty", "<b>Infer upwards from the leaves.</b> <code>w</code> is <code>int</code>, <code>2</code> is an <code>int</code> literal, and <code>int * int</code> gives <code>int</code>. So <code>double</code> is <code>int</code>, though nobody wrote that."],
      [2, "big: bool", "ty", "<b>Each result feeds the next line.</b> <code>double</code> is now known to be <code>int</code>, a comparison of two ints gives <code>bool</code>, so <code>big</code> is <code>bool</code>."],
      [3, "condition: bool ✓", "ok", "<b>Check against what is required.</b> An <code>if</code> condition must be <code>bool</code>. <code>big</code> is. Nothing to report."],
      [3, `"none" is string, function returns int`, "err", "<b>A mismatch becomes a diagnostic.</b> The <code>if</code> is the last expression, so it is the return value. One branch gives <code>int</code>, the other a <code>string</code>, and the signature promised <code>int</code>. The checker records an error with the exact source range and keeps going, so you get every error in one pass."],
    ];
    stepper(head, () => STEPS.length, (s) => {
      body.innerHTML = `<ol class="lines infer">${CODE.map((l, n) => {
        const badges = STEPS.slice(0, s + 1).filter((st) => st[0] === n);
        return `<li class="${STEPS[s][0] === n ? "on" : ""}">${highlight(l)}${badges.map((b, k) => `<span class="tybadge ${b[2]} ${b === STEPS[s] ? "fresh" : ""}">${esc(b[1])}</span>`).join("")}</li>`;
      }).join("")}</ol>`;
      note.innerHTML = STEPS[s][3];
    }, { interval: 2600 });
  };

  // -------------------------------------------------------------- map of the executable
  WIDGETS.binmap = (el) => {
    const { body, note, head } = shell(el, "One file, two authors: follow a run through the binary");
    const GROUPS = [
      ["gen", "Code generated from your BAML · came from module.o", [["main", "main", "C entry point"], ["init", "baml_program_init", "runs package initialisers"], ["tramp", "trampolines", "one per exported function"], ["fns", "your functions", "the compiled BAML"], ["stubs", "runtime-call stubs", "the way out to baml_rt_*"]]],
      ["gen", "Tables generated from your BAML · came from module.o", [["exports", "export table + pack dispatch", "names → function pointers"], ["maps", "stack maps + unwind table", "for the collector and errors"], ["meta", "type metadata + string literals", "__baml_static_meta, …"]]],
      ["rt", "Runtime, compiled from Rust · came from libbex2_runtime.a and libstd_*.a", [["rtmain", "baml_rt_main", "start-up + command line"], ["sched", "scheduler", "bex2_scheduler"], ["heap", "heap + collector", "bex2_heap"], ["rtfns", "baml_rt_* functions", "about 127 of them"], ["std", "std crates", "only the ones you reach"]]],
      ["os", "Not in the file · loaded by the operating system", [["libc", "libc + OS", "calls main, provides threads and sockets"]]],
    ];
    // [segments involved, in call order] and the caption
    const STEPS = [
      [[], "<b>The whole file.</b> Blue parts were produced by Cranelift from your BAML when you ran <code>baml pack --native</code>. Grey parts were compiled from Rust long before and copied in by the linker. After linking there is no wall between them: both are machine code at addresses in the same file, and a call from one to the other is an ordinary call instruction. Step through one run."],
      [["libc", "main"], "<b>1. The OS starts the process.</b> It loads the file and libc's start-up code calls the symbol named <code>main</code>. That function was <em>generated by Cranelift</em>; it is not your BAML <code>main</code>. It has the standard signature <code>main(argc, argv) -> int</code>."],
      [["main", "rtmain", "exports", "maps"], "<b>2. The hand-over.</b> Generated <code>main</code> makes exactly one call: <code>baml_rt_main(argc, argv, export_table, pack_dispatch, stack_maps, unwind_table, init_fn, global_count)</code>. The runtime was compiled without knowing your program exists. These pointers are how it finds out."],
      [["rtmain", "sched", "heap", "maps"], "<b>3. The runtime boots.</b> It checks the export table's version, decodes the stack maps, and creates a worker, the heap, and the scheduler. No BAML code has run yet."],
      [["sched", "init"], "<b>4. Runtime calls generated code.</b> It runs <code>init_fn</code>, the function pointer it was handed in step 2, inside a real task. That is <code>baml_program_init</code>, which sets up every package's globals in dependency order."],
      [["rtmain", "exports"], "<b>5. Which function did the user ask for?</b> The runtime reads the pack dispatch table and the export table (names, parameter names and types) and parses the command-line arguments into BAML values."],
      [["sched", "tramp", "fns"], "<b>6. Into your code.</b> The export table entry holds a pointer to a <b>trampoline</b>: a small generated adapter. The runtime calls it with the C convention; it puts the worker pointer in the register generated code expects and calls your function with BAML's internal convention."],
      [["fns", "stubs", "rtfns", "heap"], "<b>7. Your code runs, and calls back out.</b> Fast paths are inline. For anything else it calls a stub, which records where the BAML frame is (so the collector can walk your frames and skip Rust's) and then calls the <code>baml_rt_*</code> function. Steps 6 and 7 repeat thousands of times in both directions."],
      [["fns", "tramp", "rtmain", "main", "libc"], "<b>8. Unwinding the calls.</b> Your function returns to the trampoline, which returns to the runtime, which returns an exit code from <code>baml_rt_main</code> (0 success, 1 uncaught error, 2 bad arguments). Generated <code>main</code> returns it and the process ends."],
    ];
    body.innerHTML = `<div class="binmap">${GROUPS.map(([kind, title, segs]) => `<div class="bgroup ${kind}"><h6>${title}</h6><div class="bsegs">${segs.map(([id, name, sub]) => `<div class="seg" data-s="${id}"><b>${name}</b><small>${sub}</small><i></i></div>`).join("")}</div></div>`).join("")}</div>`;
    stepper(head, () => STEPS.length, (s) => {
      const [ids, text] = STEPS[s];
      body.querySelectorAll(".seg").forEach((n) => {
        const k = ids.indexOf(n.dataset.s);
        n.classList.toggle("on", k >= 0);
        n.querySelector("i").textContent = k >= 0 ? k + 1 : "";
      });
      note.innerHTML = text + (ids.length ? ` <span class="w-label">The numbers on the boxes give the order within this step.</span>` : "");
    }, { interval: 3200 });
  };
}
