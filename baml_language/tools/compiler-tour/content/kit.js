// Building blocks for step-through frames: code with highlighted lines, side-by-side panels, memory pictures.
import { highlight, esc } from "../js/h.js";

export const pre = (text, on = []) =>
  `<ol class="lines">${text
    .trim()
    .split("\n")
    .map((l, i) => `<li class="${on.includes(i) ? "on" : ""}">${highlight(l) || " "}</li>`)
    .join("")}</ol>`;
export const two = (leftTitle, left, rightTitle, right) =>
  `<div class="split" style="grid-template-columns:1fr 1fr"><div class="panel"><h6>${esc(leftTitle)}</h6>${left}</div><div class="panel"><h6>${esc(rightTitle)}</h6>${right}</div></div>`;
export const kv = (obj, chg) =>
  `<div class="kv">${Object.entries(obj)
    .map(([k, v]) => `<span>${esc(k)}</span><span class="${k === chg ? "chg" : ""}">${esc(v)}</span>`)
    .join("")}</div>`;


// Stack and heap side by side. frames: [{ name, slots: {k: v}, on? }], top of stack last. heap: [{ id, body, tone? }].
// A slot value that starts with "#" is drawn as a pointer to that heap object.
export const ptr = (v) => (String(v).startsWith("#") ? `<span class="ptr">→ ${esc(v)}</span>` : esc(v));
export const mem = (frames, heap, regs) =>
  `<div class="mem"><div><h6>${regs ? "Registers" : "Stack"}${regs ? "" : " <small>(newest frame at the bottom)</small>"}</h6>${
    regs ? `<div class="memframe"><div class="kv">${Object.entries(regs).map(([k, v]) => `<span>${esc(k)}</span><span>${ptr(v)}</span>`).join("")}</div></div><h6 style="margin-top:10px">Stack</h6>` : ""
  }${frames
    .map((f) => `<div class="memframe ${f.on ? "on" : ""} ${f.gone ? "gone" : ""}"><b>${esc(f.name)}</b><div class="kv">${Object.entries(f.slots).map(([k, v]) => `<span>${esc(k)}</span><span>${ptr(v)}</span>`).join("")}</div></div>`)
    .join("")}</div><div><h6>Heap</h6>${
    heap.length ? heap.map((o) => `<div class="memobj ${o.tone || ""}"><b>${esc(o.id)}</b> ${o.body}</div>`).join("") : `<div class="memempty">empty</div>`
  }</div></div>`;
export const gens = (nursery, old, cards) =>
  `<div class="mem"><div><h6>Nursery <small>(new objects)</small></h6>${nursery.length ? nursery.map((o) => `<div class="memobj ${o.tone || ""}"><b>${esc(o.id)}</b> ${o.body}</div>`).join("") : `<div class="memempty">empty: the cursor is back at the start</div>`}</div>
   <div><h6>Old generation</h6>${old.map((o) => `<div class="memobj ${o.tone || ""}"><b>${esc(o.id)}</b> ${o.body}</div>`).join("")}<h6 style="margin-top:10px">Card table</h6><div class="cards">${cards.map((c) => `<span class="${c ? "dirty" : ""}">${c ? "dirty" : "clean"}</span>`).join("")}</div></div></div>`;
export const qrow = (rows) => `<div class="qgraph">${rows.map(([name, state, why]) => `<div class="q ${state}"><b>${esc(name)}</b><span>${esc(why)}</span></div>`).join("")}</div>`;

