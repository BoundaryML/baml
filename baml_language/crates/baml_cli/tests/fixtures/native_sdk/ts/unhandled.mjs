// A spawned task fails and nobody awaits it: the error is thrown on its own
// and the process ends with it. Run after `tsc` compiled the SDK to ./ts_js.
const sdk = await import("./ts_js/baml_sdk/index.js");
console.log("returned", await sdk.fail_unawaited(9));
for (let i = 0; i < 2000; i++) {
  await sdk.churn(20000);
  await sdk.collect();
  // The event loop turns (no BAML call here): the reader hears the report.
  await new Promise((r) => setTimeout(r, 1));
}
console.log("never reported");
