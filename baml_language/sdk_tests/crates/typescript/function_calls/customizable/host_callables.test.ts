import { CancelToken } from "./baml_sdk/baml/spawn/index.js";
import "./baml_sdk/index.js";
import { BamlAbortError, BamlError, BamlPanic, initializeRuntimeFromBlob } from "@boundaryml/baml-bridge";
import { describe, expect, it } from "vitest";
import { BYTECODE } from "./baml_sdk/_inlinedbaml.js";
import { callback_probe } from "./baml_sdk/index.js";
import {
  FloatSize,
  Person,
  ValidationError,
  call_callback_with_optional_args_all_set,
  call_callback_with_optional_args_all_unset,
  call_callback_with_optional_args_partially_set,
  call_float_bigint_union_callback,
  call_float_callback,
  call_float_class_callback,
  call_int_callback,
  call_repeatedly,
  call_returned_callback,
  call_returned_callback_in_list,
  call_throwing_void_callback,
  call_void_callback,
  call_void_callback_three_args,
  call_void_callback_two_args,
  call_with_callback_sync,
  call_with_callback,
  call_with_class_callback,
  call_with_throwing,
  call_with_throwing_propagating,
  call_with_typed_throws,
  call_with_typed_throws_propagating,
  call_with_two_args,
  hof,
  make_adder_sync,
  make_counter_sync,
  make_pair_builder_sync,
  make_void_callback_sync,
  make_void_forwarder,
  two_cbs,
} from "./baml_sdk/host_callable_tests/index.js";
import { isTestRuntime } from "./test_runtime.js";

describe("function_calls — generated SDK host callables", () => {
  it("host_callables_throws_never_accepts_sync_and_async_callbacks_typescript_only", async () => {
    await expect(callback_probe(value => value)).resolves.toBe("native callback");
    const calls: string[] = [];
    await expect(callback_probe(async value => {
      await new Promise<void>(resolve => setTimeout(resolve, 0));
      calls.push(value);
      return value;
    })).resolves.toBe("native callback");
    expect(calls).toEqual(["native callback"]);
  });

  it("host_callables_simple_sync_callable_returns_string", async () => {
    const cb = (x: number) => `got ${x}`;

    await expect(call_with_callback(cb, 5)).resolves.toBe("got 5");
  });

  it("host_callables_async_callable_runs_to_completion", async () => {
    const cb = async (x: number) => {
      await Promise.resolve();
      return `async-${x}`;
    };
    await expect(call_with_callback(cb, 4)).resolves.toBe("async-4");
  });

  it("host_callables_two_arg_callable_unpacks_positional_args", async () => {
    const cb = (x: number, prefix: string) => `${prefix}:${x}`;

    await expect(call_with_two_args(cb, 7, "answer")).resolves.toBe(
      "answer:7",
    );
  });

  it("host_callables_int_return_callable_round_trip", async () => {
    const cb = (x: number) => x * 2;

    await expect(call_int_callback(cb, 21)).resolves.toBe(42);
  });

  it("host_callables_resolves_integral_number_for_float_return", async () => {
    await expect(call_float_callback(() => 1)).resolves.toBe(1);
  });

  it("host_callables_preserves_number_kind_for_float_bigint_union", async () => {
    const result = await call_float_bigint_union_callback(() => 1);
    expect(result).toBe(1);
    expect(typeof result).toBe("number");
  });

  it("host_callables_resolves_integral_number_for_float_class_field", async () => {
    await expect(
      call_float_class_callback(() => new FloatSize({ width: 612 })),
    ).resolves.toBe(612);
  });

  it("baml_closure_is_a_native_callable_with_host_language_arguments", async () => {
    const addTen = make_adder_sync(10);
    expect(typeof addTen).toBe("function");
    expect(addTen.callSync(5)).toBe(15);
    expect(addTen.callSync(7)).toBe(17);
    await expect(addTen(8)).resolves.toBe(18);
  });

  it("baml_closure_decodes_multiple_args_and_structured_return_values", () => {
    const build = make_pair_builder_sync(30);
    expect(build.callSync(12, "Ada")).toEqual(new Person({ name: "Ada", age: 42 }));
    expect(build.callSync(5, "Grace")).toEqual(new Person({ name: "Grace", age: 35 }));
  });

  it("baml_closure_is_reusable_and_retains_mutable_captures", () => {
    const nextValue = make_counter_sync(40);
    expect(nextValue.callSync()).toBe(41);
    expect(nextValue.callSync()).toBe(42);
  });

  it("host_callable_void_signatures", async () => {
    const seen: unknown[][] = [];
    const one = (value: number) => {
      seen.push([value]);
      return null;
    };
    const two = (value: number, label: string) => {
      seen.push([value, label]);
      return null;
    };
    const three = (value: number, label: string, flag: boolean) => {
      seen.push([value, label, flag]);
      return null;
    };

    await expect(call_void_callback(one, 1)).resolves.toBe(1);
    await expect(call_void_callback_two_args(two, 2, "two")).resolves.toBe(2);
    await expect(
      call_void_callback_three_args(three, 3, "three", true),
    ).resolves.toBe(3);

    await expect(call_throwing_void_callback(one, 4)).resolves.toBeNull();
    const thrown = new Error("void failed");
    const failing = (_value: number): null => {
      throw thrown;
    };
    await expect(call_throwing_void_callback(failing, 4)).rejects.toBe(thrown);

    expect(make_void_callback_sync().callSync()).toBeNull();

    const forward = await make_void_forwarder(two);
    await expect(forward(5, "five")).resolves.toBeNull();
    await expect(forward(6, "six")).resolves.toBeNull();

    expect(seen).toEqual([
      [1],
      [2, "two"],
      [3, "three", true],
      [4],
      [5, "five"],
      [6, "six"],
    ]);
  });

  it("host_callable_two_cbs_callbacks_named_f_and_f_returns_both_run", async () => {
    await expect(
      two_cbs((x: number) => x * 10, (x: number) => x * 100),
    ).resolves.toBe(210);
  });

  it("host_callable_hof_receives_a_baml_closure", async () => {
    const received: unknown[] = [];
    const cb = (f: { callSync(x: number): number }) => {
      received.push(f);
      return f.callSync(41) * 100 + f.callSync(1) * 2;
    };
    await expect(hof(cb)).resolves.toBe(4204);
    expect(received).toHaveLength(1);
    expect(typeof received[0]).toBe("function");
  });

  it("host_callables_surfaces_a_throwing_callback_as_a_baml_error", async () => {
    const cb = (_x: number): string => {
      throw new Error("nope");
    };

    await expect(call_with_callback(cb, 1)).rejects.toThrow(/nope|Error/);
  });

  it("host_callables_preserves_same_realm_thrown_object_identity", async () => {
    const thrown = new Error("same object");
    const callback = (): string => { throw thrown; };
    await expect(call_with_throwing_propagating(callback, 1)).rejects.toBe(thrown);
  });

  it("host_callables_preserves_arbitrary_thrown_js_values_without_hanging", async () => {
    const values: unknown[] = [
      new Error("ordinary error"),
      "string failure",
      73,
      null,
      { reason: "plain object" },
    ];

    for (const thrown of values) {
      const callback = (): string => { throw thrown; };
      try {
        await call_with_throwing_propagating(callback, 1);
        expect.unreachable("the throwing callback unexpectedly resolved");
      } catch (caught) {
        expect(caught).toBe(thrown);
      }
    }
  });

  it("host_callables_preserves_an_error_whose_stack_is_not_a_string", async () => {
    const thrown = new Error("non-string stack");
    Object.defineProperty(thrown, "stack", { value: { frames: ["host"] } });
    const callback = (): string => { throw thrown; };

    await expect(call_with_throwing_propagating(callback, 1)).rejects.toBe(thrown);
  });

  it("host_callables_completes_through_the_metadata_fallback_for_a_hostile_thrown_object", async () => {
    const thrown = new Proxy({}, {
      get(_target, property) {
        if (property === "constructor" || property === "toString") throw new Error("hostile getter");
        return undefined;
      },
    });
    const callback = (): string => { throw thrown; };

    await expect(call_with_throwing_propagating(callback, 1)).rejects.toBeInstanceOf(BamlError);
  });

  it("host_callables_preserves_a_rejected_promise_reason_by_identity", async () => {
    const thrown = { reason: "rejected Promise" };
    const callback = (_value: number) => Promise.reject(thrown);

    await expect(call_with_throwing_propagating(callback, 1)).rejects.toBe(thrown);
  });

  it("host_callables_round_trips_a_typed_baml_error_through_typed_catch_and_propagation", async () => {
    const typedValue = new ValidationError({ code: 422, message: "invalid profile", fields: ["name"] });
    const callback = (): string => { throw new BamlError("validation failed", { value: typedValue }); };
    const asyncCallback = async (): Promise<string> => {
      await Promise.resolve();
      return callback();
    };

    for (const cb of [callback, asyncCallback]) {
      await expect(call_with_typed_throws(cb, 1)).resolves.toBe("caught: invalid profile");
      try {
        await call_with_typed_throws_propagating(cb, 1);
        expect.unreachable("the typed throw unexpectedly resolved");
      } catch (caught) {
        expect(caught).toBeInstanceOf(BamlError);
        expect((caught as BamlError).value).toBeInstanceOf(ValidationError);
        expect((caught as BamlError).value).toEqual(typedValue);
      }
    }
  });

  it("host_callables_surfaces_a_wrong_callback_return_type_as_host_contract_violation", async () => {
    for (const callback of [() => "not an int", async () => "not an int"]) {
      try {
        // @ts-expect-error deliberately violate the callback return contract
        await call_int_callback(callback, 1);
        expect.unreachable("the wrong-type callback unexpectedly resolved");
      } catch (caught) {
        expect(caught).toBeInstanceOf(BamlPanic);
        expect((caught as BamlPanic).className).toBe("baml.panics.HostContractViolation");
      }
    }
  });

  it("host_callables_adopts_a_custom_thenable_exactly_once", async () => {
    let settlements = 0;
    const callback = (value: number): string => ({
      then(resolve: (result: string) => void, reject: (reason: unknown) => void) {
        settlements += 1;
        resolve(`thenable-${value}`);
        reject(new Error("late rejection"));
      },
    }) as unknown as string;
    await expect(call_with_callback(callback, 8)).resolves.toBe("thenable-8");
    expect(settlements).toBe(1);
  });

  it.runIf(isTestRuntime("web"))("host_callables_adopts_a_promise_from_a_separate_browser_realm", async () => {
    type ForeignIframe = { contentWindow: { Promise: PromiseConstructor } | null; remove(): void };
    type BrowserDocument = { createElement(name: "iframe"): ForeignIframe; body: { append(value: ForeignIframe): void } };
    const browserDocument = (globalThis as unknown as { document: BrowserDocument }).document;
    const iframe = browserDocument.createElement("iframe");
    browserDocument.body.append(iframe);
    try {
      const ForeignPromise = iframe.contentWindow?.Promise;
      if (ForeignPromise === undefined) throw new Error("iframe Promise realm unavailable");
      const callback = (value: number) => new ForeignPromise<string>(resolve => resolve(`foreign-${value}`));
      await expect(call_with_callback(callback, 9)).resolves.toBe("foreign-9");
    } finally {
      iframe.remove();
    }
  });

  it("host_callables_returns_and_invokes_a_nested_host_callable", async () => {
    const factory = () => (value: number) => `nested-${value}`;
    await expect(call_returned_callback(factory, 6)).resolves.toBe("nested-6");
    const asyncFactory = async () => async (value: number) => {
      await Promise.resolve();
      return `nested-${value}`;
    };
    await expect(call_returned_callback(asyncFactory, 6)).resolves.toBe("nested-6");
  });

  it("host_callables_returns_and_invokes_a_host_callable_nested_in_a_list", async () => {
    const factory = () => [(value: number) => `nested-list-${value}`];
    await expect(call_returned_callback_in_list(factory, 7)).resolves.toBe("nested-list-7");
    const asyncFactory = async () => [async (value: number) => {
      await Promise.resolve();
      return `nested-list-${value}`;
    }];
    await expect(call_returned_callback_in_list(asyncFactory, 7)).resolves.toBe("nested-list-7");
  });

  it("host_callables_completes_a_pending_host_call_after_runtime_replacement", async () => {
    let resolveResult!: (value: string) => void;
    let dispatched!: () => void;
    const wasDispatched = new Promise<void>((resolve) => { dispatched = resolve; });
    const callback = (_value: number) => new Promise<string>((resolve) => {
      resolveResult = resolve;
      dispatched();
    });

    const pending = call_with_callback(callback, 9);
    await wasDispatched;
    initializeRuntimeFromBlob(BYTECODE);
    resolveResult("after-replacement");
    await expect(pending).resolves.toBe("after-replacement");
  });

  it("host_callables_ignores_a_host_promise_settlement_after_its_outer_call_is_cancelled", async () => {
    const ctx = CancelToken.new_sync();
    let settle!: (value: string) => void;
    let dispatched!: () => void;
    const wasDispatched = new Promise<void>((resolve) => { dispatched = resolve; });
    const callback = (_value: number) => new Promise<string>((resolve) => {
      settle = resolve;
      dispatched();
    });

    const pending = call_with_callback(callback, 10, { $baml: { cancel: ctx } });
    await wasDispatched;
    ctx.cancel_sync();
    await expect(pending).rejects.toBeInstanceOf(BamlAbortError);
    settle("too late");
    await new Promise((resolve) => setTimeout(resolve, 0));
    await expect(call_with_callback((value) => `later-${value}`, 11)).resolves.toBe("later-11");
  });

  it("host_callables_a_cancel_token_dies_with_its_runtime", async () => {
    const ctx = CancelToken.new_sync();
    let settle!: (value: string) => void;
    let dispatched!: () => void;
    const wasDispatched = new Promise<void>((resolve) => { dispatched = resolve; });
    const callback = (_value: number) => new Promise<string>((resolve) => {
      settle = resolve;
      dispatched();
    });

    const pending = call_with_callback(callback, 12, { $baml: { cancel: ctx } });
    await wasDispatched;
    initializeRuntimeFromBlob(BYTECODE);
    expect(() => ctx.cancel_sync()).toThrow(/stale or belongs to a different BAML runtime/);
    settle("late after replacement");
    await expect(pending).resolves.toBe("late after replacement");
  });

  it.skip("host_callables_release_fires_on_drop_of_callable", async () => {
    async function callAndDrop(): Promise<WeakRef<object>> {
      let cb: ((x: number) => string) | undefined = (x: number) => `${x}`;
      const ref = new WeakRef(cb);

      await expect(call_with_callback(cb, 3)).resolves.toBe("3");
      cb = undefined;
      return ref;
    }

    const ref = await callAndDrop();
    expect(ref.deref()).toBeUndefined();
  });

  it("host_callables_round_trips_an_arrow_function_callback", async () => {
    await expect(
      call_with_callback((x: number) => `lambda-${x}`, 99),
    ).resolves.toBe("lambda-99");
  });

  it("host_callables_awaits_a_promise_returning_callback", async () => {
    const cb = async (x: number): Promise<string> => {
      await new Promise<void>((resolve) => setTimeout(resolve, 0));
      return `async-${x}`;
    };

    await expect(
      call_with_callback(cb, 4),
    ).resolves.toBe("async-4");
  });

  it("host_callables_multiple_callable_keys_are_distinct", async () => {
    const counter = { a: 0, b: 0 };
    const cbA = (x: number) => {
      counter.a += 1;
      return `a:${x}`;
    };
    const cbB = (x: number) => {
      counter.b += 1;
      return `b:${x}`;
    };

    await expect(call_with_callback(cbA, 1)).resolves.toBe("a:1");
    await expect(call_with_callback(cbB, 2)).resolves.toBe("b:2");
    expect(counter).toEqual({ a: 1, b: 1 });
  });

  it("host_callables_passes_a_generated_class_instance_into_the_callback", async () => {
    const cb = (p: Person) => {
      expect(p).toBeInstanceOf(Person);
      return `${p.name} is ${p.age}`;
    };
    const person = new Person({ name: "Ada", age: 37 });

    await expect(call_with_class_callback(cb, person)).resolves.toBe(
      "Ada is 37",
    );
  });

  it("host_callables_call_repeatedly_invokes_callback_n_times", async () => {
    const invocations: number[] = [];
    const cb = (x: number) => {
      invocations.push(x);
      return `item-${x}`;
    };

    await expect(call_repeatedly(cb, 5)).resolves.toEqual([
      "item-0",
      "item-1",
      "item-2",
      "item-3",
      "item-4",
    ]);
    expect(invocations).toEqual([0, 1, 2, 3, 4]);
  });

  it("host_callables_call_repeatedly_with_zero_n_returns_empty_list", async () => {
    const invocations: number[] = [];
    const cb = (x: number) => {
      invocations.push(x);
      return `${x}`;
    };

    await expect(call_repeatedly(cb, 0)).resolves.toEqual([]);
    expect(invocations).toEqual([]);
  });

  it("host_callables_call_with_throwing_in_baml_catches_host_callable_error", async () => {
    const cb = (_x: number): string => {
      throw new Error("boom from host");
    };

    await expect(call_with_throwing(cb, 1)).resolves.toBe("caught:Error");
  });
});

describe("function_calls — generated SDK sync guard for host callables", () => {
  it("host_callables_rejects_callable_args_on_the_generated_sync_path_instead_of_hanging", { timeout: 2_000 }, () => {
    expect(() => call_with_callback_sync((x: number) => `got ${x}`, 5)).toThrow(
      /host callable/i,
    );
  });
});

describe("function_calls — optional-arg host callables (the combination)", () => {
  const cb = (x: number, $opts?: { y?: number; z?: number }) =>
    x * 100 + ($opts?.y ?? 8) * 10 + ($opts?.z ?? 9);

  it("host_callables_omits_both_optionals_so_the_callback_s_own_defaults_apply", async () => {
    await expect(
      call_callback_with_optional_args_all_unset(cb, 5),
    ).resolves.toEqual([589]);
  });

  it("host_callables_delivers_a_single_supplied_optional_by_name_defaulting_the_rest", async () => {
    await expect(
      call_callback_with_optional_args_partially_set(cb, 5),
    ).resolves.toEqual([529, 583]);
  });

  it("host_callables_delivers_both_supplied_optionals_in_one_opts_object", async () => {
    await expect(
      call_callback_with_optional_args_all_set(cb, 5),
    ).resolves.toEqual([523]);
  });
});
