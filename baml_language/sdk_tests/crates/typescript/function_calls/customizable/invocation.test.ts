/** BEP-81 public invocation contracts. Shared names mirror Python. */
import { describe, expect, it } from 'vitest';
import { BamlAbortError } from '@boundaryml/baml-bridge';
import { hello_world_sync, hello_world, optional_args_probe_sync, optional_args_probe, OptBox, trace, type BamlOptions } from './baml_sdk/index.js';
import { CancelToken } from './baml_sdk/baml/spawn/index.js';
import { invoke, invokeSync } from "./baml_sdk/experimental.js";
// Private carrier access is for execution-context conformance only.
import { _currentExecutionContext as currentExecutionContext, _withExecutionContext as withExecutionContext } from "@boundaryml/baml-bridge";
import * as baml from './baml_sdk/host_callable_tests/index.js';
import { isTestRuntime } from './test_runtime.js';

// Web callback continuations use explicit scopes. Node inherits across await.
const asyncCallback = (body: (value: number) => Promise<number>): ((value: number) => number) => body as unknown as (value: number) => number;

describe('invocation_options', () => {
  it('four_call_forms', () => {
    const options: BamlOptions = { timeoutMs: 1000 };
    expect(optional_args_probe_sync(1)).toEqual([1, 5, 99]);
    expect(optional_args_probe_sync(1, { opt1: 7 })).toEqual([1, 7, 99]);
    expect(optional_args_probe_sync(1, { $baml: options })).toEqual([1, 5, 99]);
    expect(optional_args_probe_sync(1, { opt1: 7, $baml: options })).toEqual([1, 7, 99]);
  });
  it('four_call_forms_async', async () => {
    const options: BamlOptions = { timeoutMs: 1000 };
    expect(await optional_args_probe(1)).toEqual([1, 5, 99]);
    expect(await optional_args_probe(1, { opt1: 7 })).toEqual([1, 7, 99]);
    expect(await optional_args_probe(1, { $baml: options })).toEqual([1, 5, 99]);
    expect(await optional_args_probe(1, { opt1: 7, $baml: options })).toEqual([1, 7, 99]);
  });
  it('empty_controls', () => {
    for (const options of [undefined, {}, null, { trace: null, cancel: null, timeoutMs: null }]) {
      expect(hello_world_sync({ $baml: options })).toBe('hello world');
    }
  });
  it('omitted_argument_is_not_null', () => {
    expect(optional_args_probe_sync(1, { $baml: {} })).toEqual([1, 5, 99]);
    expect(optional_args_probe_sync(1, { opt1: null, $baml: {} })).toEqual([1, null, 99]);
  });
  it('unknown_control_rejected', () => {
    expect(() => hello_world_sync({ $baml: { unknown: true } as BamlOptions })).toThrow(/unknown/);
  });
  it('invalid_timeout_rejected', () => {
    for (const timeoutMs of [-1, .5, Infinity, NaN, 2147483648]) {
      expect(() => hello_world_sync({ $baml: { timeoutMs } })).toThrow(/timeoutMs/);
    }
  });
  it('timeout_upper_bound_accepted', () => {
    expect(hello_world_sync({ $baml: { timeoutMs: 2147483647 } })).toBe('hello world');
  });
  it('invalid_controls_rejected', () => {
    for (const options of [[], 3, { cancel: {} }, { trace: {} }]) {
      expect(() => hello_world_sync({ $baml: options as BamlOptions })).toThrow();
    }
  });
  it('legacy_controls_rejected', () => {
    for (const name of ['$ctx', '$trace', '$call']) {
      expect(() => (hello_world_sync as (...args: unknown[]) => unknown)({ [name]: null })).toThrow(/unknown optional argument/);
    }
  });
});

describe('invocation_surfaces', () => {
  it('methods_accept_controls', () => {
    const box = OptBox.make_sync(1, { $baml: {} });
    expect(box.base).toBe(8);
    expect(box.probe_sync(2, { $baml: {} })).toEqual([8, 2, 5]);
    expect(box.probe_sync(2, { opt1: null, $baml: {} })).toEqual([8, 2, null]);
  });
  it('methods_accept_controls_async', async () => {
    const box = await OptBox.make(1, { $baml: {} });
    expect(await box.probe(2, { $baml: {} })).toEqual([8, 2, 5]);
  });
  it('returned_callable_accepts_controls', async () => {
    const add = baml.make_adder_sync(3);
    expect(add.callSync(4, { $baml: {} })).toBe(7);
    expect(await add(4, { $baml: {} })).toBe(7);
  });
  it('dynamic_call_accepts_controls', () => {
    expect(invokeSync('user.optional_args_probe', { arg0: 1 }, { $baml: {} })).toEqual([1, 5, 99]);
    expect(invokeSync('user.optional_args_probe', { arg0: 1, opt1: null }, { $baml: {} })).toEqual([1, null, 99]);
  });
  it('dynamic_call_async_accepts_controls', async () => {
    expect(await invoke('user.optional_args_probe', { arg0: 1 }, { $baml: {} })).toEqual([1, 5, 99]);
    expect(await invoke(baml.make_adder_sync(3), { value: 4 }, { $baml: {} })).toBe(7);
  });
  it('specialized_callable_rejects_type_bindings', () => {
    const add = baml.make_adder_sync(3);
    expect(() => (add.callSync as (...args: unknown[]) => unknown)(4, { $types: { T: 'int' } })).toThrow(/specialized/);
    expect(() => invokeSync(add, { value: 4 }, { $types: { T: 'int' } })).toThrow(/specialized/);
  });
  it('dynamic_application_map_preserves_control_like_keys', () => {
    expect(() => invokeSync('user.hello_world', { $baml: null }, { $baml: {} })).toThrow(/\$baml/);
  });
});

describe('invocation_lifecycle', () => {
  it('pre_cancelled_call_does_not_enter_callback', async () => {
    const token = CancelToken.new_sync(); token.cancel_sync();
    const calls: number[] = [];
    await expect(baml.call_int_callback(value => { calls.push(value); return value; }, 1, { $baml: { cancel: token } })).rejects.toBeInstanceOf(BamlAbortError);
    expect(calls).toEqual([]);
  });
  it('zero_timeout_does_not_enter_callback', async () => {
    const calls: number[] = [];
    await expect(baml.call_int_callback(value => { calls.push(value); return value; }, 1, { $baml: { timeoutMs: 0 } })).rejects.toBeInstanceOf(BamlAbortError);
    expect(calls).toEqual([]);
  });
  it('composite_token_observes_every_source', async () => {
    for (const index of [0, 1]) {
      const sources = [CancelToken.new_sync(), CancelToken.new_sync()];
      const token = CancelToken.any_sync(sources); sources[index]!.cancel_sync();
      expect(token.is_cancelled_sync()).toBe(true);
      await expect(hello_world({ $baml: { cancel: token } })).rejects.toBeInstanceOf(BamlAbortError);
      expect(sources[1-index]!.is_cancelled_sync()).toBe(false);
    }
  });
  it('child_cancellation_does_not_cancel_input', async () => {
    const source = CancelToken.new_sync();
    try {
      await baml.call_int_callback(value => {
        const token = trace.current_cancel_token()!;
        token.cancel_sync();
        expect(token.is_cancelled_sync()).toBe(true);
        expect(source.is_cancelled_sync()).toBe(false);
        return value;
      }, 1, { $baml: { cancel: source } });
    } catch (error) { expect(error).toBeInstanceOf(BamlAbortError); }
    expect(source.is_cancelled_sync()).toBe(false);
    expect(await hello_world({ $baml: { cancel: source } })).toBe('hello world');
  });
  it('rejected_admission_does_not_consume_reservation', async () => {
    const reserved = trace.span_sync().reserve_sync();
    const token = CancelToken.new_sync(); token.cancel_sync();
    await expect(hello_world({ $baml: { trace: reserved, cancel: token } })).rejects.toBeInstanceOf(BamlAbortError);
    expect(hello_world_sync({ $baml: { trace: reserved } })).toBe('hello world');
  });
  it('concurrent_reservation_attaches_once', async () => {
    const reserved = trace.span_sync().reserve_sync();
    const results = await Promise.allSettled([hello_world({ $baml: { trace: reserved } }), hello_world({ $baml: { trace: reserved } })]);
    expect(results.filter(result => result.status === 'fulfilled')).toHaveLength(1);
    expect(results.filter(result => result.status === 'rejected')).toHaveLength(1);
  });
  it('live_token_cancels_after_admission', async () => {
    const token = CancelToken.new_sync();
    let entered!: () => void; const started = new Promise<void>(resolve => { entered = resolve; });
    let release!: () => void; const blocked = new Promise<void>(resolve => { release = resolve; });
    let exited = false;
    const call = baml.call_int_callback(asyncCallback(async value => { entered(); await blocked; exited = true; return value; }), 1, { $baml: { cancel: token } });
    try { await started; token.cancel_sync(); await expect(call).rejects.toBeInstanceOf(BamlAbortError); expect(exited).toBe(false); }
    finally { release(); await call.catch(() => {}); }
  });
  it('retained_effective_token_stays_live_after_callback', async () => {
    for (const retainFrame of [false, true]) {
      const source = CancelToken.new_sync();
      let captured: ReturnType<typeof currentExecutionContext>;
      await baml.call_int_callback(value => { captured = currentExecutionContext(); return value; }, 1, { $baml: { cancel: source } });
      expect(trace.current_cancel_token()).toBe(null);
      const token = retainFrame ? undefined : captured!.run(() => trace.current_cancel_token()!);
      source.cancel_sync();
      expect((token ?? captured!.run(() => trace.current_cancel_token()!)).is_cancelled_sync()).toBe(true);
      expect(captured!.run(() => trace.current_cancel_token()!)).toBe(captured!.run(() => trace.current_cancel_token()!));
      await new Promise<void>(resolve => captured!.signal.aborted ? resolve() : captured!.signal.addEventListener('abort', () => resolve(), { once: true }));
    }
  });
  it('deadline_reentry_does_not_reset_budget', async () => {
    let nested!: Promise<number>;
    const callback = withExecutionContext(async (active, value: number) => {
      await new Promise(resolve => setTimeout(resolve, 40));
      nested = active.run(() => baml.call_int_callback(asyncCallback(async inner => {
        await new Promise(resolve => setTimeout(resolve, 500)); return inner;
      }), value, { $baml: { timeoutMs: 1000 } }));
      return await nested;
    });
    await expect(baml.call_int_callback(callback as unknown as (value: number) => number, 1, { $baml: { timeoutMs: 100 } })).rejects.toBeInstanceOf(BamlAbortError);
    await expect(nested).rejects.toBeInstanceOf(BamlAbortError);
  });
});

describe('invocation_callbacks', () => {
  it('callback_frame_and_reentry', async () => {
    expect(trace.current_cancel_token()).toBe(null);
    const token = CancelToken.new_sync();
    const callback = withExecutionContext(async (active, value: number) => {
      expect(active.run(() => trace.current_cancel_token()!).is_cancelled_sync()).toBe(false);
      await Promise.resolve();
      return await active.run(() => baml.call_int_callback(inner => { expect(trace.current_cancel_token()).not.toBe(null); return inner + 1; }, value, { $baml: {} }));
    });
    expect(await baml.call_int_callback(callback as unknown as (value: number) => number, 6, { $baml: { cancel: token } })).toBe(7);
    expect(trace.current_cancel_token()).toBe(null); expect(token.is_cancelled_sync()).toBe(false);
  });
  it('null_controls_preserve_inherited_context', async () => {
    const callback = withExecutionContext(async (active, value: number) => active.run(() => baml.call_int_callback(() => trace.current_context_sync().metadata.request as number, value, { $baml: { trace: null, cancel: null, timeoutMs: null } })));
    expect(await baml.call_int_callback(callback as unknown as (value: number) => number, 1, { $baml: { trace: trace.hidden_sync().context_sync({ metadata: { request: 7 } }) } })).toBe(7);
  });
  it('configuration_snapshot_is_not_live', async () => {
    const options = { trace: trace.context_sync({ metadata: { request: 7 } }) };
    const callback = withExecutionContext(async (active, value: number) => {
      options.trace = trace.context_sync({ metadata: { request: 99 } });
      await Promise.resolve();
      expect(active.run(() => trace.current_context_sync().metadata.request)).toBe(7);
      return value;
    });
    expect(await baml.call_int_callback(callback as unknown as (value: number) => number, 1, { $baml: options })).toBe(1);
    expect(options.trace.inspect_sync().context.metadata.request).toBe(99);
  });
  it('layered_callback_context_restores_after_returned_callable', async () => {
    for (const leafThrows of [false, true]) {
      const original = new Error('leaf failed');
      const leaf = withExecutionContext(async (active, value: number) => {
        expectMetadata(trace.current_context_sync().metadata, { request: 'C', keep: 7 });
        await Promise.resolve();
        expectMetadata(active.run(() => trace.current_context_sync().metadata), { request: 'C', keep: 7 });
        if (leafThrows) throw original;
        return value + 1;
      });
      const forward = await baml.make_callback_forwarder(leaf as unknown as (value: number) => number, { $baml: { trace: trace.context_sync({ metadata: { request: 'factory' } }) } });
      const overridden = withExecutionContext(async (active, value: number) => {
        try { return await forward(value); }
        finally { expectMetadata(active.run(() => trace.current_context_sync().metadata), { request: 'C', keep: 7 }); }
      });
      const inherited = withExecutionContext(async (active, value: number) => {
        let result: number;
        try { result = await baml.call_int_callback(overridden as unknown as (value: number) => number, value, { $baml: { trace: trace.context_sync({ metadata: { request: 'C' } }) } }); }
        catch (error) { expect(leafThrows).toBe(true); expect(error).toBe(original); result = value + 1; }
        expectMetadata(active.run(() => trace.current_context_sync().metadata), { request: 'A', keep: 7 });
        expect(await active.run(() => baml.call_int_callback(v => { expectMetadata(trace.current_context_sync().metadata, { request: 'A', keep: 7 }); return v; }, value))).toBe(value);
        return result;
      });
      const outer = withExecutionContext(async (active, value: number) => {
        const result = await baml.call_int_callback(inherited as unknown as (value: number) => number, value);
        expectMetadata(active.run(() => trace.current_context_sync().metadata), { request: 'A', keep: 7 });
        return result;
      });
      expect(await baml.call_int_callback(outer as unknown as (value: number) => number, 6, { $baml: { trace: trace.hidden_sync().context_sync({ metadata: { request: 'A', keep: 7 } }) } })).toBe(7);
      expect(trace.current_cancel_token()).toBe(null); expect(trace.current_context_sync().metadata).toEqual({});
    }
  });
});

// Node's ambient async carrier has no Web equivalent.
describe.runIf(isTestRuntime('node'))('invocation_typescript_only', () => {
  // SDK_PARITY_LINT(skip): Node async carrier, native signals, and entry-time snapshots are specific to TypeScript
  it('async_callback_preserves_ambient_frame_typescript_only', async () => {
    expect(await baml.call_int_callback(asyncCallback(async value => {
      const active = currentExecutionContext();
      await Promise.resolve();
      expect(currentExecutionContext()).toBe(active);
      expectMetadata(trace.current_context_sync().metadata, { request: 'A' });
      return value;
    }), 1, { $baml: { trace: trace.context_sync({ metadata: { request: 'A' } }) } })).toBe(1);
  });
});

// Node async carrier and entry-time snapshot semantics.
describe.runIf(isTestRuntime('node'))('invocation_options_typescript_only', () => {
  // SDK_PARITY_LINT(skip): Node async carrier, native signals, and entry-time snapshots are specific to TypeScript
  it('options_snapshot_at_async_entry_typescript_only', async () => {
    const options = { timeoutMs: 1000 };
    const pending = hello_world({ $baml: options });
    options.timeoutMs = 0;
    expect(await pending).toBe('hello world');
  });
  // SDK_PARITY_LINT(skip): Node async carrier, native signals, and entry-time snapshots are specific to TypeScript
  it('native_signal_cancels_without_cancelling_input_token_typescript_only', async () => {
    const source = new AbortController();
    const token = CancelToken.new_sync();
    let entered!: () => void; const started = new Promise<void>(resolve => { entered = resolve; });
    let finished!: () => void; const exited = new Promise<void>(resolve => { finished = resolve; });
    const body = asyncCallback(async value => {
      const active = currentExecutionContext()!;
      entered();
      await new Promise<void>(resolve => active.signal.aborted ? resolve() : active.signal.addEventListener('abort', () => resolve(), { once: true }));
      expect(active.run(() => trace.current_cancel_token()!).is_cancelled_sync()).toBe(true);
      finished(); return value;
    });
    const pending = baml.call_int_callback(body, 1, { $baml: { cancel: token, signal: source.signal } });
    await started; source.abort();
    await expect(pending).rejects.toBeInstanceOf(BamlAbortError);
    await exited; expect(token.is_cancelled_sync()).toBe(false);
  });
  // SDK_PARITY_LINT(skip): Node async carrier, native signals, and entry-time snapshots are specific to TypeScript
  it('pre_aborted_native_signal_does_not_enter_callback_typescript_only', async () => {
    const source = new AbortController(); source.abort();
    let entered = false;
    await expect(baml.call_int_callback(value => { entered = true; return value; }, 1, { $baml: { signal: source.signal } })).rejects.toBeInstanceOf(BamlAbortError);
    expect(entered).toBe(false);
  });
  // Four nested BAML calls; A sets context, B inherits, C patches, D inherits.
  // Intermediate synchronous JS bodies return the child Promise; Node cannot
  // synchronously block its event loop on a child that dispatches JS work.
  // SDK_PARITY_LINT(skip): Node async carrier, native signals, and entry-time snapshots are specific to TypeScript
  it('layered_callback_context_inheritance_and_restoration_typescript_only', async () => {
    for (let modes = 0; modes < 16; modes++) {
      for (const controls of [undefined, {}, null, { trace: null, cancel: null, timeoutMs: null }]) {
        const { AsyncLocalStorage } = await import(/* @vite-ignore */ ['node', 'async_hooks'].join(':')) as typeof import('node:async_hooks');
        const local = new AsyncLocalStorage<string>();
        const rootMetadata = { request: 'A', keep: 7, remove: 9 };
        const childMetadata = { request: 'C', keep: 7, child: 1 };
        const visited: number[] = [];
        const assertLayer = (depth: number) => {
          expect(trace.current_cancel_token()).not.toBe(null);
          expect(trace.current_cancel_token()!.is_cancelled_sync()).toBe(false);
          expect(local.getStore()).toBe('application');
          const context = trace.current_context_sync();
          expectMetadata(context.metadata, depth >= 2 ? rootMetadata : childMetadata);
          expect(context.distinct_id).toBe(depth >= 2 ? 'root-id' : 'child-id');
        };
        const callbackFor = (depth: number): ((value: number) => number) => {
          const before = () => { assertLayer(depth); visited.push(depth); };
          const after = (value: number) => { assertLayer(depth); return value; };
          const child = (): Promise<number> => depth === 0 ? Promise.resolve(7) : baml.call_int_callback(callbackFor(depth - 1), depth - 1, depth === 2 ? { $baml: { trace: trace.context_sync({ distinct_id: 'child-id', metadata: { request: 'C', child: 1, remove: null } }) } } : { $baml: controls });
          if (modes & (1 << depth)) return asyncCallback(async () => { before(); await Promise.resolve(); assertLayer(depth); const value = await child(); await Promise.resolve(); return after(value); });
          return (() => { before(); return child().then(after); }) as unknown as (value: number) => number;
        };
        expect(trace.current_cancel_token()).toBe(null);
        expect(await local.run('application', () => baml.call_int_callback(callbackFor(3), 3, { $baml: { trace: trace.hidden_sync().context_sync({ distinct_id: 'root-id', metadata: rootMetadata }) } }))).toBe(7);
        expect(visited).toEqual([3, 2, 1, 0]); expect(local.getStore()).toBeUndefined();
        expect(trace.current_cancel_token()).toBe(null); expect(trace.current_context_sync().metadata).toEqual({}); expect(trace.current_context_sync().distinct_id).toBe(null);
      }
    }
  });
});

const ALLOWED_SYSTEM_CTX_KEYS = new Set([
  'baml.ctx.baml_version',
  'baml.ctx.app_version',
  'baml.ctx.os',
  'baml.ctx.os_version',
  'baml.ctx.os_distro',
  'baml.ctx.architecture',
  'baml.ctx.is_ci',
  'baml.ctx.agent_harness',
]);

function expectMetadata(actual: Record<string, unknown>, expected: Record<string, unknown>) {
  const version = actual['baml.ctx.baml_version'];
  expect(version).toEqual(expect.any(String));
  expect(version).not.toBe('');
  if (isTestRuntime('node')) {
    expect(actual['baml.ctx.os']).toEqual(expect.any(String));
    expect(actual['baml.ctx.os']).not.toBe('');
    expect(actual['baml.ctx.architecture']).toEqual(expect.any(String));
    expect(actual['baml.ctx.architecture']).not.toBe('');
    expect(actual['baml.ctx.is_ci']).toEqual(expect.any(Boolean));
  }
  const authored: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(actual)) {
    if (key.startsWith('baml.ctx.')) {
      expect(ALLOWED_SYSTEM_CTX_KEYS.has(key)).toBe(true);
    } else {
      authored[key] = value;
    }
  }
  expect(authored).toEqual(expected);
}
