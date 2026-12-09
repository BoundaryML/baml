// The deck engine. Slides live in slides/*.js and call Deck.add({...}).
//
// A slide:
//   id       unique string, used in the URL hash (#id or #id.step)
//   section  timeline key (see TIMELINE) for the progress bar
//   kind     extra class on the slide: "title", "statement", "head", ...
//   html     the slide's markup, on a 1920x1080 canvas
//   notes    speaker notes: one string, or an array with one entry per reveal step
//   steps    optional; otherwise counted from the reveal attributes below
//   onStep   optional (el, step) => void, for custom animation
//
// Reveal attributes, all keyed by step number (0 = how the slide opens):
//   data-at="2"          hidden until step 2
//   data-until="2"       hidden after step 2
//   data-on="1:hot 2-3:new"  adds "hot" from step 1 on, and "new" on steps 2 to 3 only
//   data-zoom='{"0":[0,0,1,1],"1":[.2,.6,.5,.1]}'  on a .shot frame: zoom its <img> to that
//                        rectangle (x, y, w, h as fractions of the image). Wrap the <img> in
//                        <div class="cv"> to add <div class="mark" style="left:..%;top:..%;..">
//                        highlight boxes, in % of the image, that move with the zoom.
(() => {
  const W = 1920, H = 1080;

  // The afternoon: 1:30 to 5:00, straight through, no scheduled break. Only the start time is shown;
  // everything else flexes. Widths are rough.
  const TIMELINE = [
    { key: "talk", label: "Talk", start: "1:30", mins: 30 },
    { key: "primer", label: "BAML + setup", start: "", mins: 15 },
    { key: "loop", label: "Loop + code mode · ch. 3–5", start: "", mins: 30 },
    { key: "tools", label: "Traces, saved tools, search · ch. 6–10", start: "", mins: 45 },
    { key: "repair", label: "Repair, approvals, memory · ch. 11–15", start: "", mins: 35 },
    { key: "qa", label: "Q&A", start: "", mins: 10 },
  ];

  const slides = [];
  const Deck = (window.Deck = {
    W, H, TIMELINE, slides,
    guide: "/aiesyd26",
    add(s) { slides.push(s); },

    // The thin progress bar, or the big one for the agenda slide.
    timeline(current, { big = false } = {}) {
      const segs = TIMELINE.map((t) => {
        const cls = t.key === current ? "cur" : "";
        return `<div class="tl-seg ${cls}" data-k="${t.key}" style="flex:${t.mins}">
          <i></i><span class="tl-t">${t.start || "&nbsp;"}</span><span class="tl-l">${t.label}</span></div>`;
      }).join("");
      return `<div class="tl ${big ? "big" : ""}">${segs}</div>`;
    },

    // A section title slide: a small label and a big title, nothing else.
    title(id, section, label, title, notes) {
      Deck.add({
        id, section, kind: "title", notes,
        html: `<div class="t-wrap"><div class="kicker">${label}</div><h1>${title}</h1></div>
               ${Deck.timeline(section)}`,
      });
    },
  });

  let cur = 0, step = 0, els = [], stepsOf = [];

  const nums = (el, attr) => (el.getAttribute(attr) || "").split(/\s+/).filter(Boolean);

  function countSteps(s, el) {
    if (s.steps) return s.steps;
    let max = 0;
    el.querySelectorAll("[data-at]").forEach((e) => (max = Math.max(max, +e.dataset.at)));
    el.querySelectorAll("[data-until]").forEach((e) => (max = Math.max(max, +e.dataset.until + 1)));
    el.querySelectorAll("[data-on]").forEach((e) =>
      nums(e, "data-on").forEach((t) => (max = Math.max(max, ...t.split(":")[0].split("-").map(Number)))));
    el.querySelectorAll("[data-zoom]").forEach((e) =>
      Object.keys(JSON.parse(e.dataset.zoom)).forEach((k) => (max = Math.max(max, +k))));
    if (Array.isArray(s.notes)) max = Math.max(max, s.notes.length - 1);
    return max + 1;
  }

  function zoom(frame, rect) {
    const img = frame.querySelector("img");
    if (!img || !img.naturalWidth) return;
    const fw = frame.clientWidth, fh = frame.clientHeight;
    // lay the image out at its natural size and scale it down: scaling a frame-sized copy up blurs it
    const iw = img.naturalWidth, ih = img.naturalHeight;
    const [x, y, w, h] = rect;
    const s = Math.min(fw / (w * iw), fh / (h * ih));
    let tx = fw / 2 - s * (x + w / 2) * iw;
    let ty = fh / 2 - s * (y + h / 2) * ih;
    // keep the image covering the frame where it can
    tx = Math.min(0, Math.max(fw - s * iw, tx));
    if (s * ih >= fh) ty = Math.min(0, Math.max(fh - s * ih, ty));
    // a .cv wrapper holds the image plus any .mark boxes, so marks move with the zoom
    const target = frame.querySelector(".cv") || img;
    target.style.width = iw + "px";
    target.style.height = ih + "px";
    img.style.width = iw + "px";
    target.style.transform = `translate(${tx}px, ${ty}px) scale(${s})`;
    target.style.setProperty("--s", s); // lets .mark keep a constant border width
  }

  function apply(el, k, s) {
    el.querySelectorAll("[data-at]").forEach((e) => e.classList.toggle("shown", k >= +e.dataset.at));
    el.querySelectorAll("[data-until]").forEach((e) => e.classList.toggle("gone", k > +e.dataset.until));
    el.querySelectorAll("[data-on]").forEach((e) => {
      const want = {};
      nums(e, "data-on").forEach((t) => {
        const [range, cls] = t.split(":");
        const [a, b] = range.split("-");
        want[cls] = want[cls] || (k >= +a && (b === undefined || k <= +b));
      });
      for (const [cls, on] of Object.entries(want)) e.classList.toggle(cls, on);
    });
    el.querySelectorAll("[data-zoom]").forEach((e) => {
      const z = JSON.parse(e.dataset.zoom);
      const key = Object.keys(z).map(Number).filter((n) => n <= k).sort((a, b) => b - a)[0];
      if (key !== undefined) zoom(e, z[key]);
    });
    if (s.onStep) s.onStep(el, k);
  }

  function render() {
    els.forEach((e, i) => e.classList.toggle("active", i === cur));
    apply(els[cur], step, slides[cur]);
    history.replaceState(null, "", `#${slides[cur].id}${step ? "." + step : ""}`);
    // the thin bar along the bottom: how far through the deck, counting reveal steps
    progEl.querySelector(".bar i").style.width = ((cur + (step + 1) / stepsOf[cur]) / slides.length) * 100 + "%";
    progEl.querySelector(".cnt").textContent = `${cur + 1}/${slides.length}`;
    progEl.querySelectorAll(".seg").forEach((g) => g.classList.toggle("cur", cur >= +g.dataset.a && cur < +g.dataset.b));
    renderNotes();
  }

  function go(i, k = 0) {
    cur = Math.max(0, Math.min(slides.length - 1, i));
    step = Math.max(0, Math.min(stepsOf[cur] - 1, k));
    render();
  }
  const next = () => (step < stepsOf[cur] - 1 ? go(cur, step + 1) : cur < slides.length - 1 && go(cur + 1, 0));
  const prev = () => (step > 0 ? go(cur, step - 1) : cur > 0 && go(cur - 1, stepsOf[cur - 1] - 1));

  const progEl = document.createElement("div");
  progEl.className = "prog";
  progEl.innerHTML = `<div class="nav"></div><div class="bar"><i></i><u></u></div><span class="cnt"></span><div class="tip"></div>`;

  // The navigator: hover the bottom edge and the bar opens into the deck's parts (the title slides
  // start each one). Hover to see a slide's heading, click to jump there.
  function buildNav() {
    const headOf = (el) => {
      const h = el.querySelector("h1,h2");
      const t = (h ? h.innerText : el.querySelector(".kicker")?.innerText || "").replace(/\s+/g, " ").trim();
      return t;
    };
    const groups = [];
    slides.forEach((s, i) => {
      if (i === 0 || /\btitle\b/.test(s.kind || "")) {
        const el = els[i];
        const k = i === 0 ? "Opening" : (el.querySelector(".kicker")?.innerText || "").trim();
        groups.push({ a: i, k: k.replace(/^Chapter /i, "Ch "), t: i === 0 ? "" : headOf(el) });
      }
    });
    groups.forEach((g, j) => (g.b = j + 1 < groups.length ? groups[j + 1].a : slides.length));
    const nav = progEl.querySelector(".nav"), tip = progEl.querySelector(".tip"), bar = progEl.querySelector(".bar");
    nav.innerHTML = groups.map((g) =>
      `<div class="seg" data-a="${g.a}" data-b="${g.b}" style="flex:${g.b - g.a}"><b>${g.k}</b><span>${g.t}</span></div>`).join("");
    const heads = els.map(headOf);
    const at = (x) => {
      const r = bar.getBoundingClientRect();
      return Math.max(0, Math.min(slides.length - 1, Math.floor(((x - r.left) / r.width) * slides.length)));
    };
    const showTip = (x, text) => {
      tip.textContent = text;
      tip.style.left = Math.max(8, Math.min(innerWidth - tip.offsetWidth - 8, x - tip.offsetWidth / 2)) + "px";
      tip.classList.add("on");
    };
    progEl.addEventListener("mousemove", (e) => {
      const seg = e.target.closest(".seg");
      const i = seg ? +seg.dataset.a : at(e.clientX);
      const hov = progEl.querySelector(".bar u");
      hov.style.left = ((i + 0.5) / slides.length) * 100 + "%";
      showTip(e.clientX, seg ? `${seg.querySelector("b").innerText} · ${seg.querySelector("span").innerText || "start"}`.replace(/ · $/, "")
        : `${i + 1} · ${heads[i] || slides[i].id}`);
    });
    progEl.addEventListener("mouseleave", () => tip.classList.remove("on"));
    progEl.addEventListener("click", (e) => {
      const seg = e.target.closest(".seg");
      go(seg ? +seg.dataset.a : at(e.clientX), 0);
    });
  }

  // ---- presenter notes ----
  const notesEl = document.createElement("aside");
  notesEl.className = "notes";
  notesEl.innerHTML = `<div class="n-grip" title="Drag to resize"></div><div class="n-body"></div>`;
  const notesBody = notesEl.querySelector(".n-body");

  // Size: drag the top edge to make the panel taller, and the text grows with it.
  // A− / A+ nudge the text on top of that. Both are remembered in localStorage.
  const NK = "deck-notes-size";
  let nh = 34, nOff = 0; // panel height in vh, text offset in steps
  try { ({ nh = 34, nOff = 0 } = JSON.parse(localStorage.getItem(NK)) || {}); } catch { /* first visit */ }
  function sizeNotes(save = true) {
    nh = Math.max(16, Math.min(92, nh));
    nOff = Math.max(-3, Math.min(10, nOff));
    const nf = Math.round(15 + (nh - 30) * 0.4 + nOff * 2);
    document.documentElement.style.setProperty("--nh", nh + "vh");
    document.documentElement.style.setProperty("--nf", Math.max(13, nf) + "px");
    if (save) localStorage.setItem(NK, JSON.stringify({ nh, nOff }));
  }
  sizeNotes(false);
  notesEl.querySelector(".n-grip").addEventListener("pointerdown", (e) => {
    const g = e.currentTarget;
    g.setPointerCapture(e.pointerId);
    notesEl.classList.add("sizing");
    const move = (ev) => { nh = ((innerHeight - ev.clientY) / innerHeight) * 100; sizeNotes(false); };
    const up = () => { notesEl.classList.remove("sizing"); sizeNotes(); g.removeEventListener("pointermove", move); };
    g.addEventListener("pointermove", move);
    g.addEventListener("pointerup", up, { once: true });
    e.preventDefault();
  });
  const notesBtn = document.createElement("button");
  notesBtn.className = "notes-btn";
  notesBtn.type = "button";
  notesBtn.textContent = "Notes";

  const screenText = (el) => el.innerText.replace(/\s+/g, " ").trim();

  function renderNotes() {
    if (!document.body.classList.contains("notes-open")) return;
    const s = slides[cur];
    const list = Array.isArray(s.notes) ? s.notes : [s.notes || ""];
    const items = list.map((n, i) => {
      const c = list.length > 1 ? (i === step ? "cur" : i < step ? "done" : "") : "cur";
      return `<li class="${c}">${n}</li>`;
    }).join("");
    const nxt = slides[cur + 1];
    const label = (Deck.TIMELINE.find((t) => t.key === s.section) || {}).label || "";
    notesBody.innerHTML = `
      <div class="n-head"><span>${cur + 1} / ${slides.length}</span><span>${label}</span>
        <span>step ${step + 1} of ${stepsOf[cur]}</span><span class="sp"></span>
        <button type="button" class="n-x n-sm" aria-label="Smaller text">A−</button>
        <button type="button" class="n-x n-lg" aria-label="Bigger text">A+</button>
        <button type="button" class="n-x n-half" aria-label="Half the screen">Half</button>
        <button type="button" class="n-x n-close" aria-label="Close notes">Close</button></div>
      <ol class="n-list">${items}</ol>
      ${nxt ? `<div class="n-next"><b>Next</b> ${screenText(els[cur + 1]).slice(0, 110)}</div>` : ""}`;
    notesBody.querySelectorAll('a[href^="#"]').forEach((a) => {
      a.href = Deck.guide + a.getAttribute("href");
      a.target = "_blank";
    });
    notesBody.querySelector(".n-close").onclick = toggleNotes;
    notesBody.querySelector(".n-sm").onclick = () => { nOff -= 1; sizeNotes(); };
    notesBody.querySelector(".n-lg").onclick = () => { nOff += 1; sizeNotes(); };
    notesBody.querySelector(".n-half").onclick = () => { nh = nh < 49 ? 50 : 34; sizeNotes(); };
  }
  function toggleNotes() {
    document.body.classList.toggle("notes-open");
    renderNotes();
  }

  function fit() {
    const st = document.getElementById("stage");
    const sc = Math.min(innerWidth / W, innerHeight / H);
    st.style.transform = `translate(${(innerWidth - W * sc) / 2}px, ${(innerHeight - H * sc) / 2}px) scale(${sc})`;
  }

  Deck.start = () => {
    const stage = document.getElementById("stage");
    els = slides.map((s) => {
      const el = document.createElement("section");
      el.className = `slide ${s.kind || ""}`;
      el.dataset.id = s.id;
      el.innerHTML = s.html;
      stage.appendChild(el);
      return el;
    });
    stepsOf = slides.map((s, i) => countSteps(s, els[i]));
    document.body.append(notesEl, notesBtn, progEl);
    buildNav();

    const fromHash = () => {
      const [id, k] = decodeURIComponent(location.hash.slice(1)).split(".");
      const at = slides.findIndex((s) => s.id === id);
      go(at < 0 ? 0 : at, +k || 0);
    };
    addEventListener("hashchange", fromHash);
    fit();
    addEventListener("resize", () => { fit(); render(); });
    // images change the zoom maths once they load
    stage.querySelectorAll(".shot img").forEach((img) => img.addEventListener("load", () => render()));
    fromHash();

    addEventListener("keydown", (e) => {
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      const key = e.key;
      if (["ArrowRight", "ArrowDown", " ", "PageDown", "Enter"].includes(key)) { e.preventDefault(); next(); }
      else if (["ArrowLeft", "ArrowUp", "PageUp", "Backspace"].includes(key)) { e.preventDefault(); prev(); }
      else if (key === "Home") go(0);
      else if (key === "End") go(slides.length - 1);
      else if (key === "n" || key === "N") toggleNotes();
      else if (key === "Escape" && document.body.classList.contains("notes-open")) toggleNotes();
      else if (key === "f" || key === "F") document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen();
    });
    stage.addEventListener("click", (e) => { if (!e.target.closest("a,button")) next(); });
    notesBtn.addEventListener("click", toggleNotes);
    addEventListener("mousemove", (e) => document.body.classList.toggle("near-bottom", e.clientY > innerHeight - 140));
  };
})();
