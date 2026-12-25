// Makes sync and async calls (some that wait), then returns: the process must exit by itself.
// Run after `tsc` compiled the SDK to ./ts_js.
const sdk = await import("./ts_js/baml_sdk/index.js");
console.log(sdk.echo_int_sync(1), await sdk.echo_int(2), await sdk.nap(10), await Promise.all([sdk.nap(5), sdk.nap(5)]));
try { await sdk.nap(5000, { $baml: { timeoutMs: 20 } }); } catch (e) { console.log(e.name); }
const ctl = new AbortController(); const p = sdk.nap(5000, { $baml: { signal: ctl.signal } }); ctl.abort();
try { await p; } catch (e) { console.log(e.name); }
console.log("returned");
