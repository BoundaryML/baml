// A scrubbable animation: every frame is computed from the time alone, so the slider can be
// dragged to any point, forwards or backwards. One widget so far: `tasks`.
import { esc } from "./h.js";

const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
const ease = (x) => (x <= 0 ? 0 : x >= 1 ? 1 : x * x * (3 - 2 * x));
// Piecewise-linear number track: [[t, v], ...]
const num = (t, pts) => {
  if (t <= pts[0][0]) return pts[0][1];
  for (let i = 1; i < pts.length; i++) {
    if (t <= pts[i][0]) {
      const [t0, v0] = pts[i - 1];
      const [t1, v1] = pts[i];
      return v0 + (v1 - v0) * ((t - t0) / (t1 - t0 || 1));
    }
  }
  return pts[pts.length - 1][1];
};
// Highest value the track has reached up to time t (a stack's touched pages never "untouch").
const peak = (t, pts) => Math.max(num(t, pts), ...pts.filter((p) => p[0] <= t).map((p) => p[1]));
// Step track: the value of the last entry whose time has passed.
const step = (t, pts) => {
  let v = pts[0][1];
  for (const [at, val] of pts) if (at <= t) v = val;
  return v;
};
// Movement track: [[tStart, place], ...]. Returns {from, to, k} where k eases 0..1 over `dur`.
const move = (t, pts, dur = 0.9) => {
  let i = 0;
  for (let j = 0; j < pts.length; j++) if (pts[j][0] <= t) i = j;
  return { from: pts[Math.max(0, i - 1)][1], to: pts[i][1], k: i === 0 ? 1 : ease((t - pts[i][0]) / dur) };
};
const fmtTime = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;

// Video-style controls under `host`. `render(t)` draws the frame for time t (seconds).
function player(host, { duration, chapters, render, timers }) {
  const bar = document.createElement("div");
  bar.className = "player";
  bar.innerHTML = `<div class="pl-row"><button class="btn primary pl-play" aria-label="Play or pause">Play</button>
    <div class="pl-track"><input type="range" min="0" max="${duration}" step="0.02" value="0" aria-label="Position in the animation">
      <div class="pl-marks">${chapters.map((c, i) => `<i style="left:${(c.t / duration) * 100}%" title="${esc(c.title)}"></i>`).join("")}</div></div>
    <span class="pl-time"></span>
    <select class="pl-speed" aria-label="Playback speed"><option value="0.5">0.5×</option><option value="1" selected>1×</option><option value="2">2×</option><option value="4">4×</option></select></div>
    <div class="pl-chapters">${chapters.map((c, i) => `<button data-c="${i}">${i + 1}. ${esc(c.title)}</button>`).join("")}</div>`;
  host.append(bar);
  const range = bar.querySelector("input");
  const playBtn = bar.querySelector(".pl-play");
  const timeEl = bar.querySelector(".pl-time");
  const chapBtns = [...bar.querySelectorAll(".pl-chapters button")];
  let t = 0;
  let timer = null;
  let last = 0;
  const draw = () => {
    range.value = t;
    range.style.setProperty("--p", (t / duration) * 100 + "%");
    timeEl.textContent = `${fmtTime(t)} / ${fmtTime(duration)}`;
    let ci = 0;
    chapters.forEach((c, i) => c.t <= t && (ci = i));
    chapBtns.forEach((b, i) => b.classList.toggle("on", i === ci));
    render(t, chapters[ci], ci);
  };
  const stop = () => {
    clearInterval(timer);
    timers.delete(timer);
    timer = null;
    playBtn.textContent = t >= duration ? "Replay" : "Play";
  };
  const start = () => {
    if (t >= duration) t = 0;
    last = performance.now();
    timer = setInterval(() => {
      const now = performance.now();
      t = Math.min(duration, t + ((now - last) / 1000) * +bar.querySelector(".pl-speed").value);
      last = now;
      draw();
      if (t >= duration) stop();
    }, 33);
    timers.add(timer);
    playBtn.textContent = "Pause";
  };
  playBtn.onclick = () => (timer ? stop() : start());
  range.oninput = () => {
    t = +range.value;
    if (!timer) playBtn.textContent = "Play";
    draw();
  };
  bar.querySelector(".pl-chapters").onclick = (e) => {
    const c = e.target.dataset.c;
    if (c == null) return;
    t = chapters[+c].t;
    if (!timer) playBtn.textContent = "Play";
    draw();
  };
  draw();
  return { seek: (s) => ((t = clamp(s, 0, duration)), draw()) };
}

// ---------------------------------------------------------------- tasks
// Stage coordinates are in a fixed 720 x 548 box that is scaled to the available width.
const W = 720;
const H = 560;
const WK = [{ x: 0 }, { x: 368 }]; // worker panels, each 352 wide
const SLOT_Y = 206;
const SLOT_H = 190; // drawn height of one stack
const SLOTS = { M: 0, A: 150, B: 300, C: 450 }; // x of each stack column (138 wide)
const RESERVE = 32 / 256; // bottom eighth of a 256 KiB stack is the reserve
const PLACES = {
  run0: [286, 56], run1: [654, 56],
  q00: [20, 124], q01: [56, 124], q02: [92, 124],
  q10: [388, 124],
  gq: [40, 500], wt: [250, 500], wt2: [284, 500],
  bornA: [SLOTS.A + 56, 250], bornB: [SLOTS.B + 56, 250], bornC: [SLOTS.C + 56, 250],
};
// How much of each stack is in use over time, as a fraction of its height.
const FILL = {
  M: [[0, 0.012], [5, 0.02], [22, 0.024], [66, 0.024], [68, 0.016], [70, 0.01]],
  A: [[6.8, 0], [7.4, 0.03], [26, 0.03], [28, 0.22], [30, 0.3], [30.8, 0.34], [50.5, 0.34], [52, 0.3], [56, 0.42], [60, 0.25], [63, 0.05]],
  B: [[10.2, 0], [10.8, 0.03], [17, 0.03], [19, 0.24], [21, 0.14], [24, 0.28], [28, 0.16], [33, 0.3], [37, 0.2], [40.5, 0.27], [41, 0.31], [44.5, 0.31], [45, 0.24], [47, 0.04]],
  C: [[12.2, 0], [12.8, 0.03], [35, 0.03], [37, 0.14], [46, 0.2], [54, 0.22], [59, 0.875], [59.6, 0.875], [61, 0.03]],
};
// Where each worker's stack pointer is: "s" = its own OS thread stack, otherwise a task's stack.
const SP = [
  [[0, "M"], [22.6, "s"], [25.4, "A"], [31, "s"], [34.4, "C"], [61.2, "s"], [65.4, "M"], [69, "s"]],
  [[0, "s"], [16.4, "B"], [41, "s"], [44, "B"], [47.4, "s"], [50, "A"], [63.2, "s"]],
];
const CHIP = {
  M: [[0, "run0"], [22.8, "wt2"], [64.4, "run0"]],
  A: [[6.8, "bornA"], [7.6, "q00"], [24.4, "run0"], [31.4, "wt"], [48.6, "run1"]],
  B: [[10.2, "bornB"], [11, "q01"], [15, "run1"], [41.4, "gq"], [43, "run1"]],
  C: [[12.2, "bornC"], [13, "q02"], [15.4, "q01"], [24.8, "q00"], [33.4, "run0"]],
};
const ALIVE = { M: [0, 69.4], A: [6.8, 63.4], B: [10.2, 47.4], C: [12.2, 61.4] };
const LIMIT = [
  [[0, "main.lo + 32 KiB"], [22.6, "0 (no task)"], [25.4, "A.lo + 32 KiB"], [31, "0 (no task)"], [34.4, "C.lo + 32 KiB"], [61.2, "0 (no task)"], [65.4, "main.lo + 32 KiB"], [69, "0 (no task)"]],
  [[0, "0 (no task)"], [16.4, "B.lo + 32 KiB"], [39, "usize::MAX ← watchdog"], [41, "0 (no task)"], [44, "B.lo + 32 KiB"], [47.4, "0 (no task)"], [50, "A.lo + 32 KiB"], [63.2, "0 (no task)"]],
];
const WSTATE = [
  [[0, "running main"], [22.6, "scheduler: looking for work"], [25.4, "running task A"], [31, "scheduler: parking A"], [34.4, "running task C"], [61.2, "scheduler: looking for work"], [65.4, "running main"], [69, "idle"]],
  [[0, "asleep: nothing to do"], [14.4, "awake: searching"], [16.4, "running task B"], [41, "scheduler: requeue B"], [44, "running task B"], [47.4, "scheduler: looking for work"], [50, "running task A"], [63.2, "asleep: nothing to do"]],
];
const SLOT_STATE = {
  M: [[0, "running on worker 0"], [22.6, "parked: awaiting A, B, C"], [65.4, "running on worker 0"], [69.4, "finished"]],
  A: [[0, "free"], [6.8, "runnable · never run yet"], [25.4, "running on worker 0"], [31, "parked: waiting for the network"], [47.6, "runnable: reply arrived"], [50, "running on worker 1"], [63.4, "free · back in a worker's cache"]],
  B: [[0, "free"], [10.2, "runnable · never run yet"], [16.4, "running on worker 1"], [41, "runnable: was preempted"], [44, "running on worker 1"], [47.4, "free · back in a worker's cache"]],
  C: [[0, "free"], [12.2, "runnable · never run yet"], [34.4, "running on worker 0"], [59, "fp < stack_limit → overflow error"], [61.4, "free · back in a worker's cache"]],
};
const CHAPTERS = [
  { t: 0, title: "Threads and one task", text: `<b>Two OS threads, one task.</b> The runtime started two <b>workers</b>. A worker is a real operating-system thread, with its own 8 MiB OS stack on which the scheduler loop runs. The number of workers comes from <code>BAML_WORKERS</code> or the number of CPU cores, between 1 and 64. Your program is the <b>main task</b>, running on worker 0. Its stack is a separate 8 MiB mapping. Worker 0's stack pointer (<code>sp</code>) is inside the main task's stack, not the thread's own. Worker 1 has nothing to do and is asleep, using no CPU. Below them is the <b>stack arena</b>: 64 MiB of address space reserved in one request to the OS, divided into 256 slots of 256 KiB. None of it is backed by real memory yet.` },
  { t: 6, title: "spawn", text: `<b>Spawning three tasks.</b> Each <code>spawn</code> creates a task object and takes one 256 KiB slot from the arena for its stack. No OS thread is created and normally no system call is made: workers keep up to 32 free stacks in a private list. The runtime writes a small boot frame at the top of the new stack, which is the first page the task touches, and puts the task in worker 0's local queue. Three tasks now exist and none has run. Counting the main task, there are four tasks on two threads.` },
  { t: 14, title: "Stealing", text: `<b>An idle worker steals.</b> Putting work in a queue wakes a sleeping worker. Worker 1 finds its own queue empty, looks in worker 0's, and takes task B. Then it does the one operation that makes a task run: <code>enter_task</code> saves the scheduler's registers, loads B's saved stack pointer into <code>sp</code>, and jumps. Worker 1's <code>sp</code> badge moves from its own thread stack onto B's slot. It also writes B's overflow limit into its <code>stack_limit</code> field: the bottom of B's stack plus a 32 KiB reserve. B's frames now grow downward as it calls functions.` },
  { t: 22, title: "await switches stacks", text: `<b>Main awaits, and worker 0 changes stacks.</b> Main reaches <code>await</code> on a result that is not ready. A small stub saves the registers that must survive into a <b>switch frame</b> on main's own stack, records the stack pointer in the task object, and switches <code>sp</code> back to the worker's thread stack. Main is now parked: its frames sit untouched in its stack and it uses no CPU. The scheduler loop, back on the thread stack, pops task A from the local queue and enters it the same way.` },
  { t: 30, title: "Waiting on the network", text: `<b>A waits for the network; its frames stay where they are.</b> Task A is three calls deep when it sends an HTTP request and awaits the reply. The same switch happens: registers into a switch frame on A's stack, <code>sp</code> back to the thread stack. The thread is not blocked. Nothing is copied anywhere: A's whole call chain stays in its slot, exactly as it was, until someone points a stack pointer at it again. This is what the 256 KiB is for. Worker 0 moves on to task C.` },
  { t: 38, title: "Preemption", text: `<b>A task that will not yield.</b> Task B has been in a loop with no <code>await</code> for 10 ms. A watchdog thread checks every 5 ms and writes the largest possible number into worker 1's <code>stack_limit</code>. Generated code tests that field on every loop iteration and at function entry, so within a few instructions B notices, saves a switch frame, and returns to the scheduler. The limit is reset, and B goes back into a run queue behind any other waiting work. Here nothing else is waiting, so worker 1 picks B up again. The task was interrupted without the OS being involved.` },
  { t: 46, title: "Resumed on another thread", text: `<b>The reply arrives, and A continues on a different thread.</b> B finishes, and its stack slot goes back to worker 1's free list with its touched pages still warm for the next task. Then the network poller reports that A's reply is ready and A becomes runnable. Worker 0 is busy with C, so worker 1 takes A and points its <code>sp</code> at A's slot. Task A started on thread 0 and resumes on thread 1. Its stack did not move, so every address inside it is still valid. This is why generated code never caches "my thread": it reaches the worker through a register that <code>enter_task</code> sets on every entry.` },
  { t: 54, title: "Stack overflow", text: `<b>C recurses too deep.</b> The stack is fixed at 256 KiB and cannot grow. Every function entry compares the frame pointer with <code>stack_limit</code>, which sits 32 KiB above the bottom of the slot. When C's frames reach that line, the comparison fails and the runtime raises a stack-overflow error as an ordinary BAML error, using the reserve to do it. The frames unwind and the task ends. In the default mode there is no guard page under each stack: this software check is the protection, and it is why a neighbouring task's stack is never written.` },
  { t: 62, title: "Finishing", text: `<b>Everything completes.</b> A finishes. With all three results available, main becomes runnable, worker 0 enters it again, and the program ends. Look at the totals: four tasks ran on two OS threads. The arena reserved 64 MiB of addresses, but the tasks only ever touched the shaded parts, a few hundred kilobytes in all. A task that is never deep costs a few pages, and a task waiting on I/O costs no thread at all. Drag the slider back to any moment to look again.` },
];
const DURATION = 71;
const KIB = { M: 8192, A: 256, B: 256, C: 256 };

export function registerPlayer(WIDGETS, { shell, timers }) {
  WIDGETS.tasks = (el) => {
    const { body, note } = shell(el, "Tasks and threads: drag the slider to move through time");
    const worker = (i) => `<div class="tk-worker" style="left:${WK[i].x}px">
      <h6>Worker ${i} · an OS thread</h6>
      <div class="tk-os" data-os="${i}"><b>OS thread stack · 8 MiB</b><small>the scheduler loop runs here</small></div>
      <div class="tk-f"><span>state</span><b data-wstate="${i}"></b></div>
      <div class="tk-f"><span>stack_limit</span><b data-limit="${i}"></b></div>
      <div class="tk-run"><span>running</span></div>
      <div class="tk-q"><span>local queue</span></div>
    </div>`;
    const slot = (k, title, sub) => `<div class="tk-slot ${k === "M" ? "ismain" : ""}" data-slot="${k}" style="left:${SLOTS[k]}px">
      <h6>${title}</h6><div class="tk-stack"><div class="tk-touched"></div><div class="tk-used"></div><div class="tk-sw"></div>${k === "M" ? "" : `<div class="tk-reserve"><span>32 KiB reserve</span></div>`}<div class="tk-limit"></div></div>
      <small class="tk-sub">${sub}</small><small class="tk-state"></small><small class="tk-kib"></small></div>`;
    body.innerHTML = `<div class="tk-wrap"><div class="tk-stage" style="width:${W}px;height:${H}px">
      ${worker(0)}${worker(1)}
      <div class="tk-band" style="top:${SLOT_Y - 30}px">Task stacks · ordinary memory, high addresses at the top, frames grow downward</div>
      ${slot("M", "main task", "own 8 MiB mapping")}${slot("A", "arena slot 0", "256 KiB")}${slot("B", "arena slot 1", "256 KiB")}${slot("C", "arena slot 2", "256 KiB")}
      <div class="tk-more" style="left:600px;top:${SLOT_Y}px;height:${SLOT_H}px"><b>253 more slots</b><small>reserved addresses, no memory behind them</small></div>
      <div class="tk-box" style="left:0;top:468px;width:150px"><h6>Global queue</h6></div>
      <div class="tk-box" style="left:164px;top:468px;width:236px"><h6>Parked · awaiting a result or I/O</h6></div>
      <div class="tk-box tk-count" style="left:414px;top:468px;width:306px"><h6>Totals</h6>
        <div><span>OS threads</span><b>2</b></div><div><span>tasks alive</span><b data-n="tasks"></b></div>
        <div><span>address space reserved</span><b>64 MiB + 8 MiB</b></div><div><span>memory actually touched</span><b data-n="kib"></b></div></div>
      ${["M", "A", "B", "C"].map((k) => `<div class="tk-chip c${k}" data-chip="${k}">${k === "M" ? "main" : k}</div>`).join("")}
      <div class="tk-sp w0" data-sp="0">worker 0 sp</div><div class="tk-sp w1" data-sp="1">worker 1 sp</div>
    </div></div>`;
    const stage = body.querySelector(".tk-stage");
    const wrap = body.querySelector(".tk-wrap");
    const fit = () => {
      const k = Math.min(1, wrap.clientWidth / W);
      stage.style.transform = `scale(${k})`;
      wrap.style.height = H * k + "px";
    };
    new ResizeObserver(fit).observe(wrap);
    fit();
    const q = (s) => body.querySelector(s);
    // position of a worker's sp badge when its target is `who`, at time t
    const spPos = (w, who, t) => {
      if (who === "s") return [WK[w].x + 112, 52];
      const f = num(t, FILL[who]);
      return [SLOTS[who] + 26, SLOT_Y + 14 + f * SLOT_H - 9];
    };
    const render = (t, chapter) => {
      let alive = 0;
      let kib = 0;
      for (const k of ["M", "A", "B", "C"]) {
        const s = q(`[data-slot=${k}]`);
        const f = num(t, FILL[k]);
        const p = peak(t, FILL[k]);
        s.querySelector(".tk-used").style.height = f * 100 + "%";
        s.querySelector(".tk-touched").style.height = p * 100 + "%";
        const state = step(t, SLOT_STATE[k]);
        const parked = /parked|runnable: |was preempted/.test(state);
        const sw = s.querySelector(".tk-sw");
        sw.style.top = `calc(${f * 100}% - 5px)`;
        sw.style.opacity = parked ? 1 : 0;
        s.querySelector(".tk-state").textContent = state;
        s.classList.toggle("free", /^free|finished/.test(state));
        s.classList.toggle("hot", /overflow/.test(state));
        const touched = Math.round(p * KIB[k]);
        s.querySelector(".tk-kib").textContent = p ? `touched: ${touched} KiB of ${KIB[k] === 8192 ? "8 MiB" : "256 KiB"}` : "touched: 0";
        kib += touched;
        const [born, died] = ALIVE[k];
        if (t >= born && t < died) alive++;
        const chip = q(`[data-chip=${k}]`);
        const m = move(t, CHIP[k]);
        const a = PLACES[m.from];
        const b = PLACES[m.to];
        chip.style.transform = `translate(${a[0] + (b[0] - a[0]) * m.k}px, ${a[1] + (b[1] - a[1]) * m.k}px)`;
        chip.style.opacity = clamp(Math.min((t - born) / 0.5, (died - t) / 0.5), 0, 1);
      }
      for (const w of [0, 1]) {
        const m = move(t, SP[w]);
        const a = spPos(w, m.from, t);
        const b = spPos(w, m.to, t);
        q(`[data-sp="${w}"]`).style.transform = `translate(${a[0] + (b[0] - a[0]) * m.k}px, ${a[1] + (b[1] - a[1]) * m.k}px)`;
        q(`[data-os="${w}"]`).classList.toggle("on", m.to === "s" && m.k > 0.5);
        const lim = step(t, LIMIT[w]);
        const le = q(`[data-limit="${w}"]`);
        le.textContent = lim;
        le.classList.toggle("alarm", lim.startsWith("usize"));
        q(`[data-wstate="${w}"]`).textContent = step(t, WSTATE[w]);
      }
      q("[data-n=tasks]").textContent = alive;
      q("[data-n=kib]").textContent = `${kib} KiB`;
      note.innerHTML = chapter.text;
    };
    player(body, { duration: DURATION, chapters: CHAPTERS, render, timers });
  };
}
