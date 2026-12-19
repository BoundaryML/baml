import {
    getRuntime,
    newFunctionCall as nativeNewFunctionCall,
} from './native.js';
import { encodeCallArgs, decodeCallResult } from './proto.js';
import { attachInvocation } from './call_context.js';
import type { InvocationOptions } from './invocation.js';
import { baml_bridge } from './proto/baml_cffi.js';
import { BamlType, lowerTypeToWireTy, type BamlTypeToken } from './wire_ty.js';

export type Mode = 'sync' | 'async';

export const UNSET: unique symbol = Symbol('baml.UNSET');

export interface GenericParams {
    typeParams?: readonly string[];
    classTypeParams?: readonly string[];
}

interface BuiltArgs {
    kwargs: Record<string, unknown>;
    baml?: InvocationOptions | null;
    types?: unknown;
}

type HostTypeToken = BamlType | BamlTypeToken;
type WireTypeArg = [string, baml_bridge.cffi.v1.IBamlTy | BamlType];

function resolveTypesOption(typesOpt: unknown, typeParams: readonly string[]): Array<[string, HostTypeToken]> {
    if (typeParams.length === 0) {
        if (typesOpt !== undefined && typesOpt !== null) {
            throw new TypeError(
                '$types is not accepted here: this function/method declares no generic type ' +
                'parameters of its own',
            );
        }
        return [];
    }
    if (typesOpt === undefined || typesOpt === null) {
        return [];
    }
    const example = `{ ${JSON.stringify(typeParams[0])}: 'int' }`;
    if (typeof typesOpt !== 'object' || Array.isArray(typesOpt)) {
        throw new TypeError(
            `$types must be an object mapping type-parameter names to types (e.g. ` +
            `$types: ${example}); got ${typeof typesOpt}`,
        );
    }
    const obj = typesOpt as Record<string, HostTypeToken | undefined>;
    const extra = Object.keys(obj).filter((k) => !typeParams.includes(k));
    if (extra.length) {
        throw new TypeError(
            `$types has unknown type parameter(s) ${JSON.stringify(extra)}; expected ` +
            `${JSON.stringify(typeParams)}.`,
        );
    }
    return typeParams
        .filter((name) => obj[name] !== undefined)
        .map((name) => [name, obj[name] as HostTypeToken]);
}

function receiverTypes(self: unknown): Record<string, HostTypeToken> | undefined {
    if (self != null && typeof self === 'object') {
        const t = (self as { $types?: unknown }).$types;
        if (t != null && typeof t === 'object') {
            return t as Record<string, HostTypeToken>;
        }
    }
    return undefined;
}

function buildTypeArgs(
    self: unknown,
    typesOpt: unknown,
    typeParams: readonly string[],
    classTypeParams: readonly string[],
): WireTypeArg[] {
    const wire: WireTypeArg[] = [];
    const classTypes = classTypeParams.length ? receiverTypes(self) : undefined;
    if (classTypes) {
        for (const name of classTypeParams) {
            const token = classTypes[name];
            if (token !== undefined) {
                wire.push([name, token instanceof BamlType ? token : lowerTypeToWireTy(token)]);
            }
        }
    }
    const resolved = resolveTypesOption(typesOpt, typeParams);
    if (resolved.length > 0) {
        if (classTypeParams.length && !classTypes) {
            throw new TypeError(
                '$types on a generic method requires a generic receiver carrying its class type ' +
                'args (a `$types` field on the instance)',
            );
        }
        for (const [name, token] of resolved) {
            wire.push([name, token instanceof BamlType ? token : lowerTypeToWireTy(token)]);
        }
    }
    return wire;
}

function newFunctionCall(): bigint {
    return BigInt(nativeNewFunctionCall());
}

function buildArgs(
    args: unknown[],
    requiredParamNames: readonly string[],
    optionalParamNames: readonly string[],
): BuiltArgs {
    const positionalLimit = requiredParamNames.length;
    if (args.length > positionalLimit + 1) {
        throw new TypeError(
            `got ${args.length} positional arguments but only ${positionalLimit} positional ` +
            `parameter names (${JSON.stringify(requiredParamNames)})`,
        );
    }
    const built: Record<string, unknown> = {};
    for (let i = 0; i < args.length && i < positionalLimit; i++) {
        if (args[i] === UNSET) continue;
        built[requiredParamNames[i]] = args[i];
    }
    let baml: InvocationOptions | null | undefined;
    let types: unknown;
    if (args.length > positionalLimit) {
        const opts = args[positionalLimit];
        if (opts === undefined || opts === UNSET) {
            return { kwargs: built };
        }
        if (opts === null || Array.isArray(opts) || typeof opts !== 'object') {
            throw new TypeError('optional arguments must be passed as an object');
        }
        const optionNames = new Set(optionalParamNames);
        for (const [key, value] of Object.entries(opts as Record<string, unknown>)) {
            if (key === '$baml') {
                if (value !== undefined && value !== UNSET) {
                    baml = value as InvocationOptions | null;
                }
                continue;
            }
            if (key === '$types') {
                if (value !== undefined && value !== UNSET) {
                    types = value;
                }
                continue;
            }
            if (!optionNames.has(key)) {
                throw new TypeError(`unknown optional argument ${JSON.stringify(key)}`);
            }
            if (value === undefined || value === UNSET) continue;
            built[key] = value;
        }
    }
    return { kwargs: built, baml, types };
}

export function defineFunction(
    bamlFqn: string,
    mode: Mode,
    requiredParamNames: readonly string[],
    optionalParamNames?: readonly string[] | undefined,
    generics?: GenericParams | undefined,
): (...args: unknown[]) => unknown {
    const requiredNames = [...requiredParamNames];
    const optionNames = [...(optionalParamNames ?? [])];
    const typeParams = generics?.typeParams ?? [];
    const isGeneric = typeParams.length > 0;
    const typeArgsFor = (built: BuiltArgs): WireTypeArg[] =>
        isGeneric ? buildTypeArgs(undefined, built.types, typeParams, []) : [];
    if (mode === 'sync') {
        return (...args: unknown[]): unknown => {
            const built = buildArgs(args, requiredNames, optionNames);
            const typeArgs = typeArgsFor(built);
            const rt = getRuntime();
            const callId = newFunctionCall();
            const encoded = encodeCallArgs(built.kwargs, { syncMode: true, callId, typeArgs, functionName: bamlFqn, baml: built.baml });
            const callCtxBinding = attachInvocation(encoded.bytes, callId);
            try {
                const resultBytes = rt.callFunctionSync(encoded.bytes, encoded.kwargs, encoded.cancel);
                return decodeCallResult(resultBytes);
            } finally {
                callCtxBinding.detach();
            }
        };
    }
    if (mode === 'async') {
        return async (...args: unknown[]): Promise<unknown> => {
            const built = buildArgs(args, requiredNames, optionNames);
            const typeArgs = typeArgsFor(built);
            const rt = getRuntime();
            const callId = newFunctionCall();
            const encoded = encodeCallArgs(built.kwargs, { callId, typeArgs, functionName: bamlFqn, baml: built.baml });
            const callCtxBinding = attachInvocation(encoded.bytes, callId);
            try {
                const resultBytes = await rt.callFunction(encoded.bytes, encoded.kwargs, encoded.cancel);
                return decodeCallResult(resultBytes);
            } finally {
                callCtxBinding.detach();
            }
        };
    }
    throw new Error(`mode must be 'sync' or 'async', got ${JSON.stringify(mode)}`);
}

export function defineInstanceFunction(
    bamlFqn: string,
    mode: Mode,
    requiredParamNames: readonly string[],
    optionalParamNames?: readonly string[] | undefined,
    generics?: GenericParams | undefined,
): { bind(self: unknown): (...args: unknown[]) => unknown } {
    const requiredNames = [...requiredParamNames];
    const optionNames = [...(optionalParamNames ?? [])];
    const selfName = requiredNames[0] ?? 'self';
    const rest = requiredNames.slice(1);
    const typeParams = generics?.typeParams ?? [];
    const classTypeParams = generics?.classTypeParams ?? [];
    const isGeneric = typeParams.length > 0 || classTypeParams.length > 0;

    const makeArgs = (self: unknown, args: unknown[]): BuiltArgs => {
        const built = buildArgs(args, rest, optionNames);
        built.kwargs[selfName] = self;
        return built;
    };

    return {
        bind(self: unknown): (...args: unknown[]) => unknown {
            const typeArgsFor = (built: BuiltArgs): WireTypeArg[] =>
                isGeneric ? buildTypeArgs(self, built.types, typeParams, classTypeParams) : [];
            if (mode === 'sync') {
                return (...args: unknown[]): unknown => {
                    const built = makeArgs(self, args);
                    const typeArgs = typeArgsFor(built);
                    const rt = getRuntime();
                    const callId = newFunctionCall();
                    const encoded = encodeCallArgs(built.kwargs, { syncMode: true, callId, typeArgs, functionName: bamlFqn, baml: built.baml });
                    const callCtxBinding = attachInvocation(encoded.bytes, callId);
                    try {
                        const resultBytes = rt.callFunctionSync(encoded.bytes, encoded.kwargs, encoded.cancel);
                        return decodeCallResult(resultBytes);
                    } finally {
                        callCtxBinding.detach();
                    }
                };
            }
            if (mode === 'async') {
                return async (...args: unknown[]): Promise<unknown> => {
                    const built = makeArgs(self, args);
                    const typeArgs = typeArgsFor(built);
                    const rt = getRuntime();
                    const callId = newFunctionCall();
                    const encoded = encodeCallArgs(built.kwargs, { callId, typeArgs, functionName: bamlFqn, baml: built.baml });
                    const callCtxBinding = attachInvocation(encoded.bytes, callId);
                    try {
                        const resultBytes = await rt.callFunction(encoded.bytes, encoded.kwargs, encoded.cancel);
                        return decodeCallResult(resultBytes);
                    } finally {
                        callCtxBinding.detach();
                    }
                };
            }
            throw new Error(`mode must be 'sync' or 'async', got ${JSON.stringify(mode)}`);
        },
    };
}
