import { BamlRuntime, callFunction, callFunctionSync } from '../dist/index.js';

const SOURCE = `
class Input {
    value string
}

function Echo(input: Input) -> string {
    input.value
}
`;

const CALLBACK_SOURCE = `${SOURCE}
function ReadCallback(callback: () -> Input) -> string {
    callback().value
}
`;

describe('class arguments for runtimes initialized from source', () => {
    test('accepts a plain object for both qualified and bare function names', async () => {
        const runtime = BamlRuntime.initializeRuntime('.', { 'main.baml': SOURCE });
        const kwargs = { input: { value: 'source argument' } };

        expect((await callFunction(runtime, 'user.Echo', kwargs)).result()).toBe('source argument');
        expect(callFunctionSync(runtime, 'Echo', kwargs).result()).toBe('source argument');
    });

    test('uses the same unambiguous suffix resolution as the runtime', () => {
        const runtime = BamlRuntime.initializeRuntime('.', { 'ns_records/main.baml': SOURCE });

        expect(callFunctionSync(runtime, 'Echo', {
            input: { value: 'namespaced argument' },
        }).result()).toBe('namespaced argument');
    });

    test('replaces facts on success and preserves the current facts on a failed initialization', () => {
        const runtime = BamlRuntime.initializeRuntime('.', { 'main.baml': SOURCE });
        expect(callFunctionSync(runtime, 'Echo', { input: { value: 'first' } }).result()).toBe('first');

        expect(() => BamlRuntime.initializeRuntime('.', { 'main.baml': 'class Input {' })).toThrow();
        expect(callFunctionSync(runtime, 'Echo', { input: { value: 'retained' } }).result()).toBe('retained');

        const replacement = BamlRuntime.initializeRuntime('.', {
            'main.baml': SOURCE.replaceAll('string', 'int'),
        });
        expect(callFunctionSync(replacement, 'Echo', { input: { value: 42 } }).result()).toBe(42);
    }, 30_000);

    test('a callback completes with the source types of its original call', async () => {
        const runtime = BamlRuntime.initializeRuntime('.', { 'main.baml': CALLBACK_SOURCE });

        const result = await callFunction(runtime, 'ReadCallback', {
            callback: () => {
                BamlRuntime.initializeRuntime('.', {
                    'main.baml': CALLBACK_SOURCE.replaceAll('string', 'int'),
                });
                return { value: 'original program' };
            },
        });

        expect(result.result()).toBe('original program');
        expect(callFunctionSync(runtime, 'Echo', { input: { value: 42 } }).result()).toBe(42);
    }, 30_000);

    test('validates arguments with the source types of the allocated call', () => {
        const runtime = BamlRuntime.initializeRuntime('.', { 'main.baml': SOURCE });

        expect(() => callFunctionSync(runtime, 'Echo', {
            get input() {
                BamlRuntime.initializeRuntime('.', {
                    'main.baml': SOURCE.replaceAll('string', 'int'),
                });
                return { value: 42 };
            },
        })).toThrow(/Echo: .*expected string/);
    }, 30_000);
});
