// A callback a spawned task calls after its call returned runs, provided
// something keeps Node alive until then (here a timer longer than the
// delay). With nothing pending, Node may exit before it (a known limit;
// today's back end waits). Run after `tsc` compiled the SDK to ./ts_js.
const sdk = await import("./ts_js/baml_sdk/index.js");
const keep = setTimeout(() => console.log("timer done"), 1000);
console.log("returned", await sdk.call_later((x) => {
  console.log("late callback ran", x);
  clearTimeout(keep);
  return x;
}, 200));
