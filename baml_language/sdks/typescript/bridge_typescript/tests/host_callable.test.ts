import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

import { vi } from 'vitest';

import { BamlRuntime, _hostValueCount, newFunctionCall, releaseFunctionCall } from '../dist/native.js';
import { callFunction, callFunctionSync } from '../dist/index.js';
import { encodeCallArgs } from '../dist/proto.js';
import * as hostValueRegistry from '../dist/host_value_registry.js';
import { BamlTypeMap, getTypeMap, setTypeMap } from '../dist/typemap.js';
import { BamlPanic } from '../dist/errors.js';

const CALLBACK_BAML = `
function CallCb(callback: (int) -> string, x: int) -> string {
    callback(x)
}

function CallIntCb(callback: (int) -> int, x: int) -> int {
    callback(x)
}

function CallFloatCb(callback: () -> float) -> float {
    callback()
}

function Collect() -> int {
    baml.sys.collect_garbage();
    0
}

function UnionCbs(callbacks: ((int) -> int throws never)[] | string[]) -> int {
    match (callbacks) {
        let cbs: ((int) -> int throws never)[] => cbs[0](1),
        _ => 0,
    }
}
`;

const DESCRIPTOR = readFileSync(
    fileURLToPath(
        new URL('../../../../crates/bridge_encode/fixtures/host_callable_program.descriptor', import.meta.url),
    ),
    'utf8',
).trim();

let previousTypeMap: BamlTypeMap;
beforeAll(() => {
    previousTypeMap = getTypeMap();
    setTypeMap(BamlTypeMap.fromLazyEntries({ classes: {}, enums: {}, typeAliases: {}, descriptor: DESCRIPTOR }));
});
afterAll(() => {
    setTypeMap(previousTypeMap);
});

function makeRuntime(): BamlRuntime {
    return BamlRuntime.initializeRuntime('.', { 'main.baml': CALLBACK_BAML });
}

describe('host-callable round-trip', () => {
    test('invalid target preparation releases its allocated call', () => {
        makeRuntime();
        const callId = BigInt(newFunctionCall());
        expect(() => encodeCallArgs({}, {
            callId,
            functionName: 'CallCb',
            functionHandle: '1',
        })).toThrow(/exactly one BAML call target/);
        expect(releaseFunctionCall(callId.toString())).toBe(false);
    });

    test('plain function callback returns a string', async () => {
        const rt = makeRuntime();
        const cb = (x: number) => `got ${x}`;
        const result = await callFunction(rt, 'CallCb', { callback: cb, x: 5 });
        expect(result.result()).toBe('got 5');
    });

    test('int-returning callback', async () => {
        const rt = makeRuntime();
        const cb = (x: number) => x + 1;
        const result = await callFunction(rt, 'CallIntCb', { callback: cb, x: 41 });
        expect(result.result()).toBe(42);
    });

    test('an integral Number returned for a declared float is a float', async () => {
        const rt = makeRuntime();
        const whole = await callFunction(rt, 'CallFloatCb', { callback: () => 1 });
        expect(whole.result()).toBe(1);
        const result = await callFunction(rt, 'CallFloatCb', { callback: () => 1.5 });
        expect(result.result()).toBe(1.5);
    });

    test('arrow function (lambda) callback', async () => {
        const rt = makeRuntime();
        const result = await callFunction(rt, 'CallCb', {
            callback: (x: number) => `arrow-${x}`,
            x: 12,
        });
        expect(result.result()).toBe('arrow-12');
    });

    test('multiple callables produce distinct registry entries', async () => {
        const rt = makeRuntime();
        const seen: Record<string, number> = { a: 0, b: 0 };
        const cbA = (x: number) => {
            seen.a += 1;
            return `a:${x}`;
        };
        const cbB = (x: number) => {
            seen.b += 1;
            return `b:${x}`;
        };
        const ra = await callFunction(rt, 'CallCb', { callback: cbA, x: 1 });
        expect(ra.result()).toBe('a:1');
        const rb = await callFunction(rt, 'CallCb', { callback: cbB, x: 2 });
        expect(rb.result()).toBe('b:2');
        expect(seen).toEqual({ a: 1, b: 1 });
    });
});

describe('host-callable references', () => {
    test('every callable is unregistered once BAML has let it go', async () => {
        const rt = makeRuntime();
        const before = _hostValueCount();
        for (let x = 0; x < 4; x += 1) {
            const result = await callFunction(rt, 'CallCb', { callback: (value: number) => `n${value}`, x });
            expect(result.result()).toBe(`n${x}`);
        }
        for (let attempt = 0; attempt < 20 && _hostValueCount() > before; attempt += 1) {
            await callFunction(rt, 'Collect', {});
        }
        expect(_hostValueCount()).toBeLessThanOrEqual(before);
    });

    test('a call whose arguments do not encode gives back the callable it registered', async () => {
        const rt = makeRuntime();
        const before = _hostValueCount();
        await expect(callFunction(rt, 'CallCb', { callback: (x: number) => `${x}`, x: 'not an int' }))
            .rejects.toThrow();
        expect(_hostValueCount()).toBe(before);
    });
});

describe('host-callable error surfacing', () => {
    test('throwing callback surfaces as a BAML error containing the message', async () => {
        const rt = makeRuntime();
        const cb = (_x: number): string => {
            throw new Error('oops');
        };
        await expect(
            callFunction(rt, 'CallCb', { callback: cb, x: 1 })
        ).rejects.toThrow(/oops|Error/);
    });

    test('a panic a callback re-raises stays that panic whatever the callable declares', async () => {
        const rt = makeRuntime();
        const value: Record<string, unknown> = Object.create(null);
        value.message = 'tripped';
        Object.defineProperty(value, '$class', { value: 'baml.panics.UserPanic', enumerable: false });
        const cb = (_x: number): number => {
            throw new BamlPanic('tripped', { value, className: 'baml.panics.UserPanic' });
        };
        const outcome = await callFunction(rt, 'UnionCbs', { callbacks: [cb] }).then(
            () => 'returned',
            (error: unknown) => error,
        );
        expect(outcome).toBeInstanceOf(BamlPanic);
        expect(String((outcome as Error).message)).toMatch(/UserPanic|tripped/);
        expect(String((outcome as Error).message)).not.toMatch(/HostContractViolation/);
    });

    test('TypeError surfaces with the message', async () => {
        const rt = makeRuntime();
        const cb = (_x: number): string => {
            throw new TypeError('bad');
        };
        await expect(
            callFunction(rt, 'CallCb', { callback: cb, x: 2 })
        ).rejects.toThrow(/bad|TypeError/);
    });

    test('native error round-trips with `raised === caught` identity', async () => {
        const spy = vi.spyOn(hostValueRegistry, 'tryRehydrateHostValueByKey');
        try {
            const rt = makeRuntime();
            const raised = new Error('identity-check');
            const cb = (_x: number): string => {
                throw raised;
            };
            await expect(callFunction(rt, 'CallCb', { callback: cb, x: 1 })).rejects.toBe(raised);
            expect(spy).toHaveBeenCalled();
        } finally {
            spy.mockRestore();
        }
    });

    test('custom Error subclass round-trips with identity + extra fields preserved', async () => {
        class MyDomainError extends Error {
            readonly code: number;
            constructor(message: string, code: number) {
                super(message);
                this.name = 'MyDomainError';
                this.code = code;
            }
        }
        const rt = makeRuntime();
        const raised = new MyDomainError('domain failure', 42);
        const cb = (_x: number): string => {
            throw raised;
        };
        const caught = await callFunction(rt, 'CallCb', { callback: cb, x: 1 }).catch(e => e);
        expect(caught).toBe(raised);
        expect(caught).toBeInstanceOf(MyDomainError);
        expect((caught as MyDomainError).code).toBe(42);
    });

    test('two errors raised in quick succession do not collide in the registry', async () => {
        const rt = makeRuntime();
        const raisedFirst = new Error('first');
        const raisedSecond = new Error('second');
        const caughtFirst = await callFunction(rt, 'CallCb', {
            callback: (_x: number): string => { throw raisedFirst; },
            x: 1,
        }).catch(e => e);
        const caughtSecond = await callFunction(rt, 'CallCb', {
            callback: (_x: number): string => { throw raisedSecond; },
            x: 2,
        }).catch(e => e);
        expect(caughtFirst).toBe(raisedFirst);
        expect(caughtSecond).toBe(raisedSecond);
        expect(caughtFirst).not.toBe(caughtSecond);
    });
});

describe('host-callable async (Promise) callbacks', () => {
    test('async function returning a string resolves through the dispatch path', async () => {
        const rt = makeRuntime();
        const cb = async (x: number): Promise<string> => {
            await new Promise<void>((resolve) => setImmediate(resolve));
            return `async-${x}`;
        };
        const result = await callFunction(rt, 'CallCb', { callback: cb, x: 4 });
        expect(result.result()).toBe('async-4');
    });

    test('callback returning a manually-resolved Promise also works', async () => {
        const rt = makeRuntime();
        const cb = (x: number): Promise<string> =>
            new Promise((resolve) => setImmediate(() => resolve(`promise-${x}`)));
        const result = await callFunction(rt, 'CallCb', { callback: cb, x: 7 });
        expect(result.result()).toBe('promise-7');
    });

    test('rejected Promise surfaces as a BAML error', async () => {
        const rt = makeRuntime();
        const cb = (_x: number): Promise<string> =>
            Promise.reject(new RangeError('out of range'));
        await expect(
            callFunction(rt, 'CallCb', { callback: cb, x: 9 })
        ).rejects.toThrow(/out of range|RangeError/);
    });

    test('rejected Promise round-trips with `raised === caught` identity', async () => {
        const rt = makeRuntime();
        const raised = new Error('async-identity-check');
        const cb = (_x: number): Promise<string> => Promise.reject(raised);
        await expect(
            callFunction(rt, 'CallCb', { callback: cb, x: 1 })
        ).rejects.toBe(raised);
    });

    test('async custom Error subclass round-trips with identity + extra fields preserved', async () => {
        class AsyncDomainError extends Error {
            readonly code: number;
            constructor(message: string, code: number) {
                super(message);
                this.name = 'AsyncDomainError';
                this.code = code;
            }
        }
        const rt = makeRuntime();
        const raised = new AsyncDomainError('async domain failure', 7);
        const cb = async (_x: number): Promise<string> => {
            await new Promise<void>((resolve) => setImmediate(resolve));
            throw raised;
        };
        const caught = await callFunction(rt, 'CallCb', { callback: cb, x: 1 }).catch(e => e);
        expect(caught).toBe(raised);
        expect(caught).toBeInstanceOf(AsyncDomainError);
        expect((caught as AsyncDomainError).code).toBe(7);
    });
});

describe('host-callable sync-call guard', () => {
    test('a host callable on the sync path fast-fails instead of hanging', () => {
        const rt = makeRuntime();
        const cb = (x: number) => `got ${x}`;
        expect(() => {
            callFunctionSync(rt, 'CallCb', { callback: cb, x: 5 });
        }).toThrow(/host callable/i);
    });

    test('the sync-guard error names the async API', () => {
        const rt = makeRuntime();
        let caught: unknown;
        try {
            callFunctionSync(rt, 'CallCb', { callback: (x: number) => `${x}`, x: 1 });
        } catch (err) {
            caught = err;
        }
        expect(caught).toBeInstanceOf(Error);
        expect((caught as Error).message).toMatch(/async/i);
    });

    test('the sync guard only fires for function args, not scalars', () => {
        const rt = makeRuntime();
        expect(() => callFunctionSync(rt, 'CallCb', { callback: 'not a function', x: 1 })).toThrow(/argument `callback`: expected .*-> string/);
        expect(() => callFunctionSync(rt, 'CallCb', { callback: () => 0, x: 1 })).toThrow(/host callable/i);
    });
});

describe('host-callable always completes on abnormal paths', () => {
    test('a callback returning an unencodable value surfaces as an error, not a hang', async () => {
        const rt = makeRuntime();
        const cb = (_x: number): unknown => 10n;
        await expect(
            callFunction(rt, 'CallCb', { callback: cb, x: 1 })
        ).rejects.toThrow();
    });

    test('a callback throwing a value with a hostile toString still completes', async () => {
        const rt = makeRuntime();
        const hostile = {
            get message(): string {
                throw new Error('cannot read message');
            },
            toString(): string {
                throw new Error('cannot stringify');
            },
        };
        const cb = (_x: number): string => {
            throw hostile;
        };
        await expect(
            callFunction(rt, 'CallCb', { callback: cb, x: 1 })
        ).rejects.toThrow();
    });
});

describe('host-callable concurrent invocations', () => {
    test('multiple in-flight async callbacks resolve independently', async () => {
        const rt = makeRuntime();
        let active = 0;
        let maxActive = 0;
        const cb = async (x: number): Promise<string> => {
            active += 1;
            maxActive = Math.max(maxActive, active);
            await new Promise<void>((resolve) => setImmediate(resolve));
            await new Promise<void>((resolve) => setImmediate(resolve));
            active -= 1;
            return `n${x}`;
        };
        const promises = Array.from({ length: 8 }, (_, i) =>
            callFunction(rt, 'CallCb', { callback: cb, x: i })
        );
        const results = (await Promise.all(promises)).map((r) => r.result());
        expect(results.sort()).toEqual(['n0', 'n1', 'n2', 'n3', 'n4', 'n5', 'n6', 'n7']);
        expect(maxActive).toBeGreaterThanOrEqual(1);
    });
});
