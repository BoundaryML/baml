/** BEP-81 public invocation contracts. Shared names mirror Python. */
import { describe, expect, it } from 'vitest';
import {
  BamlAbortError,
  ListRef,
  hello_world,
  optional_args_probe,
  OptBox,
  type BamlOptions,
} from './baml_sdk/index.js';
import { CancelToken  } from './baml_sdk/baml/spawn/index.js';
import * as baml from './baml_sdk/host_callable_tests/index.js';

const asyncCallback = (body: (value: number) => Promise<number>): ((value: number) => number) =>
  body as unknown as (value: number) => number;

describe('invocation_options', async () => {
  it('four_call_forms', async () => {
    const options: BamlOptions = { timeoutMs: 1000 };
    expect([...(await optional_args_probe(1))]).toEqual([1, 5, 99]);
    expect([...(await optional_args_probe(1, { opt1: 7 }))]).toEqual([1, 7, 99]);
    expect([...(await optional_args_probe(1, { $baml: options }))]).toEqual([1, 5, 99]);
    expect([...(await optional_args_probe(1, { opt1: 7, $baml: options }))]).toEqual([1, 7, 99]);
  });
  it('four_call_forms_async', async () => {
    const options: BamlOptions = { timeoutMs: 1000 };
    expect([...(await optional_args_probe(1))]).toEqual([1, 5, 99]);
    expect([...(await optional_args_probe(1, { opt1: 7 }))]).toEqual([1, 7, 99]);
    expect([...(await optional_args_probe(1, { $baml: options }))]).toEqual([1, 5, 99]);
    expect([...(await optional_args_probe(1, { opt1: 7, $baml: options }))]).toEqual([1, 7, 99]);
  });
  it('empty_controls', async () => {
    for (const options of [undefined, {}, null, { trace: null, cancel: null, timeoutMs: null }]) {
      expect(await hello_world({ $baml: options })).toBe('hello world');
    }
  });
  it('omitted_argument_is_not_null', async () => {
    expect([...(await optional_args_probe(1, { $baml: {} }))]).toEqual([1, 5, 99]);
    expect([...(await optional_args_probe(1, { opt1: null, $baml: {} }))]).toEqual([1, null, 99]);
  });
  it('unknown_control_rejected', async () => {
    await expect(hello_world({ $baml: { unknown: true } as BamlOptions })).rejects.toThrow(/unknown/);
  });
  it('invalid_timeout_rejected', async () => {
    for (const timeoutMs of [-1, 0.5, Infinity, NaN, 2147483648]) {
      await expect(hello_world({ $baml: { timeoutMs } })).rejects.toThrow(/timeoutMs/);
    }
  });
  it('timeout_upper_bound_accepted', async () => {
    expect(await hello_world({ $baml: { timeoutMs: 2147483647 } })).toBe('hello world');
  });
  it('invalid_controls_rejected', async () => {
    for (const options of [[], 3, { cancel: {} }]) {
      await expect(hello_world({ $baml: options as BamlOptions })).rejects.toThrow();
    }
  });
  it('legacy_controls_rejected', async () => {
    for (const name of ['$ctx', '$trace', '$call']) {
      await expect((hello_world as (...args: unknown[]) => Promise<unknown>)({ [name]: null })).rejects.toThrow(/unknown optional argument/);
    }
  });
});

describe('invocation_surfaces', async () => {
  it('methods_accept_controls', async () => {
    const box = await OptBox.make(1, { $baml: {} });
    expect(box.base).toBe(8);
    expect([...(await box.probe(2, { $baml: {} }))]).toEqual([8, 2, 5]);
    expect([...(await box.probe(2, { opt1: null, $baml: {} }))]).toEqual([8, 2, null]);
  });
  it('methods_accept_controls_async', async () => {
    const box = await OptBox.make(1, { $baml: {} });
    expect([...(await box.probe(2, { $baml: {} }))]).toEqual([8, 2, 5]);
  });
  it('returned_callable_accepts_controls', async () => {
    const add = await baml.make_adder(3);
    expect(add.callSync(4, { $baml: {} })).toBe(7);
    expect(await add(4, { $baml: {} })).toBe(7);
  });
});

describe('invocation_lifecycle', async () => {
  it('pre_cancelled_call_does_not_enter_callback', async () => {
    const token = await CancelToken.new();
    await token.cancel();
    const calls: number[] = [];
    await expect(
      baml.call_int_callback(value => { calls.push(value); return value; }, 1, { $baml: { cancel: token } }),
    ).rejects.toBeInstanceOf(BamlAbortError);
    expect(calls).toEqual([]);
  });
  it('zero_timeout_does_not_enter_callback', async () => {
    const calls: number[] = [];
    await expect(
      baml.call_int_callback(value => { calls.push(value); return value; }, 1, { $baml: { timeoutMs: 0 } }),
    ).rejects.toBeInstanceOf(BamlAbortError);
    expect(calls).toEqual([]);
  });
  it('composite_token_observes_every_source', async () => {
    for (const index of [0, 1]) {
      const sources = [await CancelToken.new(), await CancelToken.new()];
      const token = await CancelToken.any(new ListRef<CancelToken>(CancelToken, sources));
      await sources[index]!.cancel();
      expect(await token.is_cancelled()).toBe(true);
      await expect(hello_world({ $baml: { cancel: token } })).rejects.toBeInstanceOf(BamlAbortError);
      expect(await sources[1 - index]!.is_cancelled()).toBe(false);
    }
  });
  it('live_token_cancels_after_admission', async () => {
    const token = await CancelToken.new();
    let entered!: () => void;
    const started = new Promise<void>(resolve => { entered = resolve; });
    let release!: () => void;
    const blocked = new Promise<void>(resolve => { release = resolve; });
    let exited = false;
    const call = baml.call_int_callback(
      asyncCallback(async value => { entered(); await blocked; exited = true; return value; }),
      1,
      { $baml: { cancel: token } },
    );
    call.catch(() => {});
    try {
      await started;
      await token.cancel();
      await expect(call).rejects.toBeInstanceOf(BamlAbortError);
      expect(exited).toBe(false);
    } finally {
      release();
      await call.catch(() => {});
    }
  });
  it('pre_aborted_native_signal_does_not_enter_callback_typescript_only', async () => {
    const controller = new AbortController();
    controller.abort();
    const calls: number[] = [];
    await expect(
      baml.call_int_callback(value => { calls.push(value); return value; }, 1, { $baml: { signal: controller.signal } }),
    ).rejects.toBeInstanceOf(BamlAbortError);
    expect(calls).toEqual([]);
  });
});
