// A spawned task fails and nobody awaits it, in a program that only makes
// sync calls: as today's SDK, the error is thrown on its own and the process
// ends with it. Run after `tsc` compiled the SDK to ./ts_js.
const sdk = await import("./ts_js/baml_sdk/index.js");
console.log("returned", sdk.fail_unawaited_sync(9));
for (let i = 0; i < 2000; i++) {
  sdk.churn_sync(20000);
  sdk.collect_sync();
  // The event loop turns (no BAML call here): the reader hears the report.
  await new Promise((r) => setTimeout(r, 1));
}
console.log("never reported");
