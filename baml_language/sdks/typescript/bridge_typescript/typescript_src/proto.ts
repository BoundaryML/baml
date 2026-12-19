import { baml_bridge } from './proto/baml_cffi.js';
import {
    BamlHandle,
    HandleKey,
    BamlImage,
    BamlAudio,
    BamlVideo,
    BamlPdf,
    completeHostCallValue,
    completeHostCallThrow,
    completeHostCallRaised,
    completeHostCallBridgeFailure,
    getRuntime,
    newFunctionCall,
    releaseFunctionCall,
    invocationClockNs,
    _releaseWireHandle,
    _traceSelection,
} from './native.js';
import { attachInvocation } from './call_context.js';
import type { InvocationOptions, InvokeOptions } from './invocation.js';
import { BamlStream } from './stream.js';
import { BamlFunctionSpec } from './function_spec.js';
import { BamlAbortError, BamlCancelledError, BamlClientError, BamlError, BamlInvalidArgumentError, BamlPanic, type BamlErrorDetail } from './errors.js';
import { hostMarker } from './host_marker.js';
import { handleExitPanic, runHostCallback, currentExecutionState, observeHostCallbackResult, registerCallableDispatch } from './platform.js';
import {
    registerHostOpaque,
    releaseHostOpaque,
    tryRehydrateHostValueByKey,
} from './host_value_registry.js';
import { BamlTypeMap, getTypeMap } from './typemap.js';
import {
    BamlType,
    BamlTypeMetadataRow,
    liveKeys,
    lowerTypeToWireTy,
    outboundTyToBamlTypeToken,
    type BamlTypeToken,
} from './wire_ty.js';

const CallFunctionArgs = baml_bridge.cffi.v1.CallFunctionArgs;
const BamlOutboundValue = baml_bridge.cffi.v1.BamlOutboundValue;
const BamlOutboundResult = baml_bridge.cffi.v1.BamlOutboundResult;
const BamlToHostCall = baml_bridge.cffi.v1.BamlToHostCall;
const BamlValuePromptAst = baml_bridge.cffi.v1.BamlValuePromptAst;
const InboundValue = baml_bridge.cffi.v1.InboundValue;
const InboundClassValue = baml_bridge.cffi.v1.InboundClassValue;
const InboundMapEntry = baml_bridge.cffi.v1.InboundMapEntry;
const BamlHandleType = baml_bridge.cffi.v1.BamlHandleType;
const CANCELLED_PANIC_CLASS = 'baml.panics.Cancelled';
const bamlClosureHandles = new WeakMap<object, BamlHandle>();

export interface EncodeCallArgsOptions {
    callId: bigint;
    baml?: InvocationOptions | null;
    syncMode?: boolean;
    functionName?: string;
    functionHandle?: HandleKey;
    typeArgs?: Array<[string, baml_bridge.cffi.v1.IBamlTy | BamlType]>;
}

export interface BamlPromptCallOptions {
    $baml?: InvocationOptions | null;
}

export interface BamlPromptMessage {
    role: string;
    content: string;
    parts: unknown[];
    metadata: Record<string, unknown>;
}

export class BamlPrompt {
    private constructor(private readonly wire: baml_bridge.cffi.v1.IBamlValuePromptAst) {}

    static _fromWire(wire: baml_bridge.cffi.v1.IBamlValuePromptAst): BamlPrompt {
        return new BamlPrompt(BamlPrompt.cloneWire(wire));
    }

    _wireCopy(): baml_bridge.cffi.v1.IBamlValuePromptAst {
        return BamlPrompt.cloneWire(this.wire);
    }

    toJSON(): unknown {
        return BamlValuePromptAst.toObject(
            BamlValuePromptAst.create(this._wireCopy()),
            { arrays: true, objects: true },
        );
    }

    async text(options?: BamlPromptCallOptions): Promise<string> {
        return await this._callAsync('ai.Prompt.text', options) as string;
    }

    textSync(options?: BamlPromptCallOptions): string {
        return this._callSync('ai.Prompt.text', options) as string;
    }

    text_sync(options?: BamlPromptCallOptions): string {
        return this.textSync(options);
    }

    async messages(options?: BamlPromptCallOptions): Promise<BamlPromptMessage[]> {
        return await this._callAsync('ai.Prompt.messages', options) as BamlPromptMessage[];
    }

    messagesSync(options?: BamlPromptCallOptions): BamlPromptMessage[] {
        return this._callSync('ai.Prompt.messages', options) as BamlPromptMessage[];
    }

    messages_sync(options?: BamlPromptCallOptions): BamlPromptMessage[] {
        return this.messagesSync(options);
    }

    private _callSync(fqn: string, options?: BamlPromptCallOptions): unknown {
        const callId = BigInt(newFunctionCall());
        const encoded = encodeCallArgs(
            { self: this },
            { syncMode: true, callId, functionName: fqn, baml: options?.$baml },
        );
        const callCtxBinding = attachInvocation(encoded.bytes, callId);
        try {
            return decodeCallResult(getRuntime().callFunctionSync(encoded.bytes, encoded.kwargs, encoded.cancel));
        } finally {
            callCtxBinding.detach();
        }
    }

    private async _callAsync(fqn: string, options?: BamlPromptCallOptions): Promise<unknown> {
        const callId = BigInt(newFunctionCall());
        const encoded = encodeCallArgs(
            { self: this },
            { callId, functionName: fqn, baml: options?.$baml },
        );
        const callCtxBinding = attachInvocation(encoded.bytes, callId);
        try {
            return decodeCallResult(await getRuntime().callFunction(encoded.bytes, encoded.kwargs, encoded.cancel));
        } finally {
            callCtxBinding.detach();
        }
    }

    private static cloneWire(
        wire: baml_bridge.cffi.v1.IBamlValuePromptAst,
    ): baml_bridge.cffi.v1.IBamlValuePromptAst {
        return BamlValuePromptAst.decode(BamlValuePromptAst.encode(wire).finish());
    }
}

const REFERENCE_TOKEN: unique symbol = Symbol('baml.reference');

export class BamlReference {
    private readonly _handle: BamlHandle;
    readonly $types: Readonly<Record<string, BamlType>> | undefined;

    constructor(
        token: typeof REFERENCE_TOKEN,
        handle: BamlHandle,
        types?: Readonly<Record<string, BamlType>>,
    ) {
        if (token !== REFERENCE_TOKEN) {
            throw new TypeError(`${new.target.name} is the runtime's own; pass the instance you received`);
        }
        this._handle = handle;
        this.$types = types;
    }

    static _fromHandle(handle: BamlHandle, types?: Readonly<Record<string, BamlType>>): BamlReference {
        return new this(REFERENCE_TOKEN, handle, types);
    }

    _toHandle(): BamlHandle {
        return this._handle;
    }
}

type BamlMediaValue = BamlImage | BamlAudio | BamlVideo | BamlPdf;

function wireMedia(value: BamlMediaValue): baml_bridge.cffi.v1.IBamlValueMedia {
    const media = value instanceof BamlImage ? 1
        : value instanceof BamlAudio ? 2
        : value instanceof BamlPdf ? 3
        : 4;
    const mimeType = value.mimeType() ?? undefined;
    const url = value.url();
    if (url !== null) return { media, mimeType, url };
    const name = value.name();
    if (name !== null) return { media, mimeType, fileContent: { name, base64: value.base64() } };
    return { media, mimeType, base64: value.base64() };
}

function genericParamNames(value: object): string[] | null {
    const ctor = (value as { constructor?: { $generic?: unknown } }).constructor;
    const g = ctor?.$generic;
    if (Array.isArray(g) && g.length > 0 && g.every((x) => typeof x === 'string')) {
        return g as string[];
    }
    return null;
}


export interface EncodedCall {
    bytes: Buffer;
    kwargs: Record<string, unknown>;
    cancel: unknown;
}

export function encodeCallArgs(kwargs: Record<string, unknown>, options: EncodeCallArgsOptions): EncodedCall {
    const callId = options.callId;
    if (callId === 0n) {
        throw new TypeError('callId must be a nonzero uint64');
    }
    try {
        if (options.functionName !== undefined && options.functionHandle !== undefined) {
            throw new TypeError('exactly one BAML call target may be set');
        }
        const snapshot = snapshotInvocation(options.baml, callId);
        const typeArgs = (options.typeArgs ?? []).map(([typeVar, value]) => ({
            typeVar,
            typeValue: value instanceof BamlType ? value._wireCopy() : value,
        }));
        const msg = CallFunctionArgs.fromObject({
            callId: callId.toString(),
            typeArgs,
            functionName: options.functionName,
            functionHandle: options.functionHandle,
            invocation: snapshot.wire,
        });
        const bytes = Buffer.from(CallFunctionArgs.encode(msg).finish());
        encodedInvocationOwners.set(bytes, snapshot);
        return { bytes, kwargs: { ...kwargs }, cancel: snapshot.cancel ?? null };
    } catch (err) {
        releaseFunctionCall(callId.toString());
        throw err;
    }
}

type HostLeaf =
    | { bytes: Uint8Array }
    | { bytes: Uint8Array; cloned: string }
    | { bytes: Uint8Array; sentAgain: string };

const LEAF_HANDLE = 0;
const LEAF_IMAGE = 1;
const LEAF_AUDIO = 2;
const LEAF_VIDEO = 3;
const LEAF_PDF = 4;
const LEAF_PROMPT = 5;
const LEAF_TYPE_VALUE = 6;

function keyToDecimal(key: HandleKey): string {
    return (BigInt.asUintN(32, BigInt(key.high)) << 32n | BigInt.asUintN(32, BigInt(key.low))).toString();
}

const HOST_VALUE_HANDLE_TYPES: ReadonlySet<number> = new Set([
    baml_bridge.cffi.v1.BamlHandleType.HOST_VALUE_CALLABLE,
    baml_bridge.cffi.v1.BamlHandleType.HOST_VALUE_OPAQUE,
]);

function handleLeaf(handle: BamlHandle): HostLeaf {
    const key = handle._cloneKeyForWire();
    const bytes = InboundValue.encode(InboundValue.create({ handle: { key, handleType: handle.handleType } })).finish();
    if (HOST_VALUE_HANDLE_TYPES.has(handle.handleType)) return { bytes, sentAgain: keyToDecimal(key) };
    return { bytes, cloned: keyToDecimal(key) };
}

function handleOf(value: unknown): BamlHandle | undefined {
    if (value instanceof BamlHandle) return value;
    if (value instanceof BamlStream || value instanceof BamlFunctionSpec || value instanceof BamlReference) return value._toHandle();
    if (typeof value === 'function') return bamlClosureHandles.get(value);
    return undefined;
}

const typedArrayKind = Object.getOwnPropertyDescriptor(
    Object.getPrototypeOf(Uint8Array.prototype) as object,
    Symbol.toStringTag,
)!.get as (this: unknown) => string | undefined;

export const hostAdapter = {
    isUint8Array(value: unknown): boolean {
        return typedArrayKind.call(value) === 'Uint8Array';
    },
    isPlainObject(value: unknown): boolean {
        if (value === null || typeof value !== 'object') return false;
        const proto = Object.getPrototypeOf(value);
        if (proto === null || proto === Object.prototype) return true;
        return Object.getPrototypeOf(proto) === null && typeof proto.constructor === 'function' && proto.constructor.name === 'Object';
    },
    classOf(value: unknown): string | undefined {
        if (value === null || typeof value !== 'object') return undefined;
        const proto = Object.getPrototypeOf(value);
        if (proto === null) {
            const named = (value as { $class?: unknown }).$class;
            return typeof named === 'string' && named !== '' ? named : undefined;
        }
        if (proto === Object.prototype) return undefined;
        const fqn = getTypeMap().jsTypeToBamlType((value as object).constructor);
        return fqn === '' ? undefined : fqn;
    },
    typeArgsOf(value: unknown): Uint8Array[] | undefined {
        const params = genericParamNames(value as object);
        if (params === null) return undefined;
        const userTypes = (value as { $types?: Record<string, BamlTypeToken | BamlType> }).$types;
        if (!params.every((param) => userTypes?.[param] !== undefined)) return undefined;
        return params.map((param) => {
            const token = userTypes![param];
            const wire = token instanceof BamlType ? token._wireCopy() : lowerTypeToWireTy(token);
            return baml_bridge.cffi.v1.BamlTy.encode(baml_bridge.cffi.v1.BamlTy.create(wire ?? {})).finish();
        });
    },
    tupleTypeOf(value: unknown): Uint8Array | undefined {
        const ty = carriedTupleType(value);
        return ty === undefined ? undefined : baml_bridge.cffi.v1.BamlTy.encode(baml_bridge.cffi.v1.BamlTy.create(ty)).finish();
    },
    leafKindOf(value: unknown): number | undefined {
        if (value instanceof BamlType) return LEAF_TYPE_VALUE;
        if (value instanceof BamlPrompt) return LEAF_PROMPT;
        if (value instanceof BamlImage) return LEAF_IMAGE;
        if (value instanceof BamlAudio) return LEAF_AUDIO;
        if (value instanceof BamlVideo) return LEAF_VIDEO;
        if (value instanceof BamlPdf) return LEAF_PDF;
        if (handleOf(value) !== undefined) return LEAF_HANDLE;
        return undefined;
    },
    leafOf(value: unknown): HostLeaf {
        if (value instanceof BamlType) {
            return { bytes: InboundValue.encode(InboundValue.create({ tyValue: value._wireCopy() })).finish() };
        }
        if (value instanceof BamlPrompt) {
            return { bytes: InboundValue.encode(InboundValue.create({ promptAstValue: value._wireCopy() })).finish() };
        }
        if (value instanceof BamlImage || value instanceof BamlAudio || value instanceof BamlVideo || value instanceof BamlPdf) {
            return { bytes: InboundValue.encode(InboundValue.create({ mediaValue: wireMedia(value) })).finish() };
        }
        const handle = handleOf(value);
        if (handle !== undefined) return handleLeaf(handle);
        throw new TypeError(`${hostAdapter.describe(value)} is not a leaf`);
    },
    dispatchFor(fn: (...args: unknown[]) => unknown): unknown {
        return registerCallableDispatch(makeHostCallableDispatch(fn), hostMarker(fn)?.marker);
    },
    describe(value: unknown): string {
        if (value === null) return 'null';
        if (Array.isArray(value)) return `array of length ${value.length}`;
        if (typeof value === 'object') {
            const name = (value as object).constructor?.name ?? 'object';
            return name === 'Object' ? `object with ${Object.keys(value as object).length} keys` : name;
        }
        if (typeof value === 'function') return 'function';
        if (typeof value === 'symbol') return 'symbol';
        let shown = typeof value === 'string' ? JSON.stringify(value) : String(value);
        if (shown.length > 48) shown = `${shown.slice(0, 48)}…`;
        return `${typeof value} ${shown}`;
    },
};

interface InvocationSnapshot {
    wire: baml_bridge.cffi.v1.IInvocationOptions;
    cancel: unknown;
    signal?: AbortSignal | null;
    retained: unknown[];
}
const encodedInvocationOwners = new WeakMap<Uint8Array, InvocationSnapshot>();
export function encodedInvocation(bytes: Uint8Array): InvocationSnapshot | undefined { return encodedInvocationOwners.get(bytes); }

function snapshotInvocation(options: InvocationOptions | null | undefined, callId: bigint): InvocationSnapshot {
    if (options != null && (typeof options !== 'object' || Array.isArray(options))) throw new TypeError('$baml must be an options object or null');
    const snapshot = { ...(options ?? {}) };
    for (const key of Object.keys(snapshot)) {
        if (!['trace', 'cancel', 'timeoutMs', 'signal'].includes(key)) throw new TypeError(`unknown $baml option ${JSON.stringify(key)}`);
    }
    const wire: baml_bridge.cffi.v1.IInvocationOptions = { inheritedState: currentExecutionState(), hostEnvironment: callId.toString() };
    if (snapshot.timeoutMs != null) {
        if (!Number.isInteger(snapshot.timeoutMs) || snapshot.timeoutMs < 0 || snapshot.timeoutMs > 2147483647) throw new TypeError('timeoutMs must be an integer from 0 through 2147483647');
        const deadline = BigInt(invocationClockNs(callId.toString())) + BigInt(snapshot.timeoutMs) * 1000000n;
        if (deadline > 18446744073709551615n) throw new RangeError('timeout deadline exceeds the runtime clock range');
        wire.deadlineNs = deadline.toString();
    }
    if (snapshot.signal != null && !(snapshot.signal instanceof AbortSignal)) throw new TypeError('signal must be an AbortSignal');
    const retained: unknown[] = [snapshot.cancel];
    const typeMap = getTypeMap();
    if (snapshot.trace != null) {
        const Options = typeMap.getClass('trace.Options') as new (...args: any[]) => object;
        const Reserved = typeMap.getClass('trace.ReservedSpan') as new (...args: any[]) => object;
        if (!(snapshot.trace instanceof Options) && !(snapshot.trace instanceof Reserved)) throw new TypeError('trace must be generated trace.Options or trace.ReservedSpan');
        const [selection, reservation] = _traceSelection((snapshot.trace as BamlReference)._toHandle(), callId.toString());
        wire.trace = baml_bridge.cffi.v1.TraceSelection.decode(selection);
        retained.push(snapshot.trace, reservation);
    }
    if (snapshot.cancel != null) {
        const Token = typeMap.getClass('baml.spawn.CancelToken') as new (...args: any[]) => object;
        if (!(snapshot.cancel instanceof Token)) throw new TypeError('cancel must be a generated baml.spawn.CancelToken');
    }
    return { wire, cancel: snapshot.cancel, signal: snapshot.signal, retained };
}

export function invokeTarget(target: string | ((...args: any[]) => unknown), args: Record<string, unknown>, options: InvokeOptions | undefined, asynchronous: boolean): unknown {
    if (args == null || typeof args !== 'object' || Array.isArray(args)) throw new TypeError('arguments must be a string-keyed object');
    const handle = typeof target === 'function' ? bamlClosureHandles.get(target) : undefined;
    if (typeof target !== 'string' && !handle) throw new TypeError('target must be a BAML name or returned callable');
    const types = options?.$types ?? {};
    if (typeof types !== 'object' || Array.isArray(types)) throw new TypeError('$types must be a binding object');
    if (handle && Object.keys(types).length) throw new TypeError('specialized BAML callable handles do not accept $types');
    const typeArgs: Array<[string, baml_bridge.cffi.v1.IBamlTy | BamlType]> = Object.entries(types).map(([name, type]) => [name, type instanceof BamlType ? type : lowerTypeToWireTy(type)]);
    const callId = BigInt(newFunctionCall());
    const encoded = encodeCallArgs(args, { callId, typeArgs, baml: options?.$baml, syncMode: !asynchronous, ...(handle ? { functionHandle: handle.key } : { functionName: target as string }) });
    const binding = attachInvocation(encoded.bytes, callId);
    if (asynchronous) {
        try { return getRuntime().callFunction(encoded.bytes, encoded.kwargs, encoded.cancel).then(decodeCallResult).finally(() => binding.detach()); }
        catch (error) { binding.detach(); throw error; }
    }
    try { return decodeCallResult(getRuntime().callFunctionSync(encoded.bytes, encoded.kwargs, encoded.cancel)); }
    finally { binding.detach(); }
}

const MAX_BIGINT_HEX_LEN = (1 << 28) / 4 + 2;
function parseHexBigint(s: string): bigint {
    const magnitude = s.startsWith('-') ? s.slice(1) : s;
    if (magnitude.length === 0 || !/^[0-9a-fA-F]+$/.test(magnitude)) {
        throw new Error(
            `Invalid bigint hex on the wire: ${JSON.stringify(s)}`,
        );
    }
    if (magnitude.length > MAX_BIGINT_HEX_LEN) {
        throw new Error(
            `bigint hex exceeds the workspace cap (${magnitude.length} chars, limit ${MAX_BIGINT_HEX_LEN})`,
        );
    }
    return s.startsWith('-')
        ? -BigInt(`0x${magnitude}`)
        : BigInt(`0x${magnitude}`);
}

function decodeValueHolder(
    holder: baml_bridge.cffi.v1.IBamlOutboundValue,
    typeMap: BamlTypeMap,
    ownership?: Set<baml_bridge.cffi.v1.IBamlOutboundHandle>,
): unknown {
    if (holder.nullValue != null) return null;
    if (holder.stringValue != null) return holder.stringValue;
    if (holder.intValue != null) return Number(holder.intValue);
    if (holder.bigintValue != null) {
        return parseHexBigint(holder.bigintValue as string);
    }
    if (holder.floatValue != null) return holder.floatValue;
    if (holder.boolValue != null) return holder.boolValue;
    if (holder.uint8arrayValue != null) return holder.uint8arrayValue;
    if (holder.tyValue) {
        for (const record of liveRecords.get(holder.tyValue) ?? []) ownership?.delete(record);
        return BamlType._fromWire(holder.tyValue);
    }
    if (holder.classValue) {
        return decodeClass(holder.classValue, typeMap, ownership);
    }
    if (holder.enumValue) {
        return decodeEnum(holder.enumValue, typeMap);
    }
    if (holder.literalValue) {
        const lit = holder.literalValue as baml_bridge.cffi.v1.BamlLiteralValue;
        switch (lit.literal) {
            case 'stringValue':
                return lit.stringValue;
            case 'intValue':
                return Number(lit.intValue);
            case 'boolValue':
                return lit.boolValue;
            case 'bigintValue':
                return parseHexBigint(lit.bigintValue ?? '');
            case 'floatValue':
                return Number(lit.floatValue);
        }
    }
    if (holder.tupleValue) {
        const items = (holder.tupleValue.items || []).map(item => decodeValueHolder(item, typeMap, ownership));
        const carried = holder.tupleValue.tupleType;
        if (carried?.tuple) carriedTupleTypes.set(items, carried);
        return items;
    }
    if (holder.listValue) {
        return (holder.listValue.items || []).map(item => decodeValueHolder(item, typeMap, ownership));
    }
    if (holder.mapValue) {
        const obj: Record<string, unknown> = Object.create(null);
        for (const entry of holder.mapValue.entries || []) {
            if (entry.key != null && entry.value) {
                obj[entry.key] = decodeValueHolder(entry.value, typeMap, ownership);
            }
        }
        return obj;
    }
    if (holder.unionVariantValue && holder.unionVariantValue.value) {
        return decodeValueHolder(holder.unionVariantValue.value, typeMap, ownership);
    }
    if (holder.handleValue) {
        const ht = holder.handleValue.handleType ?? 0;
        if (ht === BamlHandleType.HANDLE_UNSPECIFIED) {
            throw new BamlError('decoded handle has HANDLE_UNSPECIFIED handle_type');
        }
        const handle = new BamlHandle(holder.handleValue.key, ht);
        ownership?.delete(holder.handleValue);
        if (ht === BamlHandleType.FUNCTION_REF) {
            return decodeBamlClosure(handle, holder.handleValue.ty?.function);
        }
        if (ht === BamlHandleType.ADT_MEDIA_IMAGE) return BamlImage._fromHandle(handle);
        if (ht === BamlHandleType.ADT_MEDIA_AUDIO) return BamlAudio._fromHandle(handle);
        if (ht === BamlHandleType.ADT_MEDIA_VIDEO) return BamlVideo._fromHandle(handle);
        if (ht === BamlHandleType.ADT_MEDIA_PDF) return BamlPdf._fromHandle(handle);
        if (ht === BamlHandleType.ADT_FUNCTION_SPEC) {
            return BamlFunctionSpec._fromHandle(handle, 'ai.FunctionSpec');
        }
        if (ht === BamlHandleType.ADT_TAGGED_HEAP_HANDLE) {
            const fqn = holder.handleValue.ty?.classTy?.name ?? '';
            const Cls = typeMap.getClass(fqn) as { _fromHandle(h: BamlHandle, classFqn: string): unknown };
            return Cls._fromHandle(handle, fqn);
        }
        if (ht === BamlHandleType.ADT_RUNTIME_VALUE) {
            return decodeRuntimeValue(handle, holder.handleValue.ty, typeMap);
        }
        return handle;
    }
    if (holder.mediaValue) {
        const media = holder.mediaValue;
        const mimeType = media.mimeType ?? undefined;
        const construct = <T>(type: {
            fromUrl(value: string, mimeType?: string): T;
            fromFileContent(file: string, base64: string, mimeType?: string): T;
            fromBase64(value: string, mimeType?: string): T;
        }): T => {
            if (media.url != null) return type.fromUrl(media.url, mimeType);
            if (media.base64 != null) return type.fromBase64(media.base64, mimeType);
            if (media.fileContent != null) {
                return type.fromFileContent(media.fileContent.name ?? '', media.fileContent.base64 ?? '', mimeType);
            }
            throw new BamlError('decoded media value has no payload');
        };
        switch (media.media) {
            case 1: return construct(BamlImage);
            case 2: return construct(BamlAudio);
            case 3: return construct(BamlPdf);
            case 4: return construct(BamlVideo);
            default: throw new BamlError(`decoded media value has unsupported kind ${media.media ?? 0}`);
        }
    }
    if (holder.promptAstValue) {
        return BamlPrompt._fromWire(holder.promptAstValue);
    }
    return null;
}

const LIVE_REFERENCES = new Map<string, WeakRef<BamlReference>>();
const FORGET_REFERENCE = new FinalizationRegistry<string>((key) => {
    if (LIVE_REFERENCES.get(key)?.deref() === undefined) {
        LIVE_REFERENCES.delete(key);
    }
});

function referenceKey(handle: BamlHandle): string {
    return `${handle.key.high}:${handle.key.low}`;
}

const carriedTupleTypes = new WeakMap<object, baml_bridge.cffi.v1.IBamlTy>();

export function carriedTupleType(value: unknown): baml_bridge.cffi.v1.IBamlTy | undefined {
    if (!Array.isArray(value)) return undefined;
    const ty = carriedTupleTypes.get(value);
    return ty?.tuple?.items?.length === value.length ? ty : undefined;
}

function decodeRuntimeValue(
    handle: BamlHandle,
    ty: baml_bridge.cffi.v1.IBamlTy | null | undefined,
    typeMap: BamlTypeMap,
): unknown {
    const fqn = ty?.classTy?.name;
    if (!fqn) return handle;
    let Cls: unknown;
    try {
        Cls = typeMap.getClass(fqn);
    } catch {
        return handle;
    }
    if (typeof Cls === 'function' && Cls.prototype instanceof BamlReference) {
        const key = referenceKey(handle);
        const live = LIVE_REFERENCES.get(key)?.deref();
        if (live !== undefined) return live;
        const reference = wrapReference(Cls as unknown as typeof BamlReference, handle, ty, fqn);
        LIVE_REFERENCES.set(key, new WeakRef(reference));
        FORGET_REFERENCE.register(reference, key);
        return reference;
    }
    throw new BamlError(`a runtime value of the class ${fqn} has no reference wrapper`);
}

function wrapReference(
    Cls: typeof BamlReference,
    handle: BamlHandle,
    ty: baml_bridge.cffi.v1.IBamlTy | null | undefined,
    fqn: string,
): BamlReference {
    const Reference = Cls as typeof BamlReference & { $generic?: readonly string[] };
    const params = Reference.$generic;
    if (!params) return Reference._fromHandle(handle);
    const args = ty?.classTy?.typeArgs ?? [];
    if (args.length !== params.length) {
        throw new BamlError(
            `a runtime value of the class ${fqn} came with ${args.length} type argument(s); ` +
            `the class takes ${params.length}`,
        );
    }
    const types: Record<string, BamlType> = {};
    params.forEach((name, index) => {
        types[name] = BamlType._fromWire(args[index]!);
    });
    return Reference._fromHandle(handle, types);
}

function decodeBamlClosure(
    handle: BamlHandle,
    functionTy: baml_bridge.cffi.v1.IBamlTyFunction | null | undefined,
): (...args: unknown[]) => unknown {
    const params = functionTy?.params ?? [];
    const required = params.filter(
        (param) => param.mode !== baml_bridge.cffi.v1.BamlTyFunctionParamMode.BAML_TY_FUNCTION_PARAM_MODE_OPTIONAL,
    );
    const optional = params.filter(
        (param) => param.mode === baml_bridge.cffi.v1.BamlTyFunctionParamMode.BAML_TY_FUNCTION_PARAM_MODE_OPTIONAL,
    );
    const requiredNames = required.map((param, index) => param.name ?? `arg${index}`);
    const optionalNames = new Set(optional.map((param, index) => param.name ?? `arg${required.length + index}`));

    const prepare = (args: unknown[], asynchronous: boolean): unknown => {
        let baml: InvocationOptions | null | undefined;
        if (args.length > requiredNames.length + 1) {
            throw new TypeError(
                `got ${args.length} arguments but this BAML closure accepts ` +
                `${requiredNames.length} required arguments and one optional-arguments object`,
            );
        }
        const kwargs: Record<string, unknown> = {};
        const positionalCount = Math.min(args.length, requiredNames.length);
        for (let index = 0; index < positionalCount; index += 1) {
            kwargs[requiredNames[index]] = args[index];
        }
        if (args.length > requiredNames.length) {
            const options = args[requiredNames.length];
            if (options != null && (Array.isArray(options) || typeof options !== 'object')) {
                throw new TypeError('optional BAML closure arguments must be passed as an object');
            }
            for (const [name, value] of Object.entries((options ?? {}) as Record<string, unknown>)) {
                if (name === '$baml') { baml = value as InvocationOptions | null | undefined; continue; }
                if (name === '$types') {
                    if (value != null && (typeof value !== 'object' || Array.isArray(value) || Object.keys(value).length)) throw new TypeError('specialized BAML callable handles do not accept $types');
                    continue;
                }
                if (!optionalNames.has(name)) {
                    throw new TypeError(`unknown optional argument ${JSON.stringify(name)}`);
                }
                if (value !== undefined) kwargs[name] = value;
            }
        }
        return invokeTarget(closure, kwargs, { $baml: baml }, asynchronous);
    };
    const closure = async (...args: unknown[]): Promise<unknown> => await prepare(args, true);
    Object.defineProperty(closure, 'callSync', { value: (...args: unknown[]) => prepare(args, false) });
    bamlClosureHandles.set(closure, handle);
    return closure;
}

function decodeClass(
    classValue: baml_bridge.cffi.v1.IBamlValueClass,
    typeMap: BamlTypeMap,
    ownership?: Set<baml_bridge.cffi.v1.IBamlOutboundHandle>,
): unknown {
    const fieldDict: Record<string, unknown> = {};
    for (const entry of classValue.fields || []) {
        if (entry.key != null && entry.value) {
            fieldDict[entry.key] = decodeValueHolder(entry.value, typeMap, ownership);
        }
    }
    const fqn = classValue.name ?? '';
    if (fqn) {
        let Cls: unknown;
        try {
            Cls = typeMap.getClass(fqn);
        } catch {
            Cls = undefined;
        }
        if (Cls !== undefined) {
            if (
                (Cls === BamlImage || Cls === BamlAudio || Cls === BamlVideo || Cls === BamlPdf)
                && '_data' in fieldDict
            ) {
                return fieldDict._data;
            }
            const Ctor = Cls as (new (init: Record<string, unknown>) => unknown) & {
                $generic?: readonly string[];
            };
            const instance = new Ctor(fieldDict);
            const params = Array.isArray(Ctor.$generic) ? Ctor.$generic : null;
            const typeArgs = classValue.typeArgs;
            if (params && typeArgs && typeArgs.length) {
                const types: Record<string, BamlTypeToken | undefined> = {};
                params.forEach((p, i) => {
                    types[p] = outboundTyToBamlTypeToken(typeArgs[i]);
                });
                Object.defineProperty(instance, '$types', {
                    value: types,
                    enumerable: false,
                    writable: true,
                    configurable: true,
                });
            }
            return instance;
        }
    }
    const obj: Record<string, unknown> = Object.create(null);
    for (const [k, v] of Object.entries(fieldDict)) obj[k] = v;
    if (fqn) {
        Object.defineProperty(obj, '$class', { value: fqn, enumerable: false, writable: false, configurable: true });
    }
    return obj;
}

function decodeEnum(
    enumValue: baml_bridge.cffi.v1.IBamlValueEnum,
    typeMap: BamlTypeMap,
): unknown {
    const fqn = enumValue.name ?? '';
    const variant = enumValue.value;
    if (fqn && variant != null) {
        let En: unknown;
        try {
            En = typeMap.getEnum(fqn);
        } catch {
            En = undefined;
        }
        if (En !== undefined && variant in (En as Record<string, unknown>)) {
            return (En as Record<string, unknown>)[variant];
        }
    }
    return variant;
}

export function decodeOutboundValue(data: Buffer | Uint8Array): unknown {
    const msg = BamlOutboundValue.decode(data instanceof Buffer ? data : Buffer.from(data));
    const ownership = new Set<baml_bridge.cffi.v1.IBamlOutboundHandle>();
    collectHostCallHandles(msg, ownership);
    try { return decodeValueHolder(msg, getTypeMap(), ownership); }
    finally { releaseOwnership(ownership); }
}

function pinRecord(handle: baml_bridge.cffi.v1.IBamlOutboundHandle): baml_bridge.cffi.v1.IBamlOutboundHandle | undefined {
    const pin = handle.pin;
    if (pin == null) return undefined;
    if (typeof pin === 'number' ? pin === 0 : (pin.low === 0 && pin.high === 0)) return undefined;
    return { key: pin, handleType: BamlHandleType.HOST_VALUE_PIN };
}

function releaseOwnership(ownership: Iterable<baml_bridge.cffi.v1.IBamlOutboundHandle>): void {
    for (const handle of ownership) {
        try {
            _releaseWireHandle(handle.key as HandleKey);
        } catch {
        }
    }
}

const liveRecords = new WeakMap<baml_bridge.cffi.v1.IBamlTy, baml_bridge.cffi.v1.IBamlOutboundHandle[]>();

function forEachReference(
    holder: baml_bridge.cffi.v1.IBamlOutboundValue,
    visit: (holder: baml_bridge.cffi.v1.IBamlOutboundValue) => void,
): void {
    if (holder.handleValue || holder.tyValue) {
        visit(holder);
    } else if (holder.listValue) {
        for (const item of holder.listValue.items ?? []) forEachReference(item, visit);
    } else if (holder.tupleValue) {
        for (const item of holder.tupleValue.items ?? []) forEachReference(item, visit);
    } else if (holder.mapValue || holder.classValue) {
        const entries = holder.mapValue?.entries ?? holder.classValue?.fields ?? [];
        for (const entry of entries) {
            if (entry.value) forEachReference(entry.value, visit);
        }
    } else if (holder.unionVariantValue?.value) {
        forEachReference(holder.unionVariantValue.value, visit);
    }
}

function collectHostCallHandles(
    holder: baml_bridge.cffi.v1.IBamlOutboundValue,
    ownership: Set<baml_bridge.cffi.v1.IBamlOutboundHandle>,
): void {
    forEachReference(holder, (found) => {
        if (found.handleValue) {
            if (HOST_VALUE_HANDLE_TYPES.has(found.handleValue.handleType ?? 0)) {
                const pin = pinRecord(found.handleValue);
                if (pin) ownership.add(pin);
            } else {
                ownership.add(found.handleValue);
            }
        } else if (found.tyValue) {
            const records = liveKeys(found.tyValue).map((key) => ({ key }));
            liveRecords.set(found.tyValue, records);
            for (const record of records) ownership.add(record);
        }
    });
}

function collectPins(
    holder: baml_bridge.cffi.v1.IBamlOutboundValue | null | undefined,
    pins: baml_bridge.cffi.v1.IBamlOutboundHandle[],
): void {
    if (!holder) return;
    forEachReference(holder, (found) => {
        if (found.handleValue && HOST_VALUE_HANDLE_TYPES.has(found.handleValue.handleType ?? 0)) {
            const pin = pinRecord(found.handleValue);
            if (pin) pins.push(pin);
        }
    });
}

export function decodeHostCall(data: Buffer | Uint8Array): {
    positional: unknown[];
    optional: Record<string, unknown>;
} {
    const msg = BamlToHostCall.decode(data instanceof Buffer ? data : Buffer.from(data));
    const ownership = new Set<baml_bridge.cffi.v1.IBamlOutboundHandle>();
    for (const arg of msg.args ?? []) {
        if (arg.value) collectHostCallHandles(arg.value, ownership);
    }
    try {
        const typeMap = getTypeMap();
        const positional: unknown[] = [];
        const optional: Record<string, unknown> = {};
        for (const arg of msg.args ?? []) {
            const value = arg.value ? decodeValueHolder(arg.value, typeMap, ownership) : undefined;
            if (arg.isOptionalArg) {
                optional[arg.argName ?? ''] = value;
            } else {
                positional.push(value);
            }
        }
        return { positional, optional };
    } finally {
        releaseOwnership(ownership);
    }
}

function reshapeHostArgs(positional: unknown[], optional: Record<string, unknown>): unknown[] {
    if (Object.keys(optional).length === 0) {
        return positional;
    }
    return [...positional, optional];
}

function unwrapUnionVariant(
    holder: baml_bridge.cffi.v1.IBamlOutboundValue | null | undefined
): baml_bridge.cffi.v1.IBamlOutboundValue | null | undefined {
    let h = holder;
    while (h?.unionVariantValue?.value) {
        h = h.unionVariantValue.value;
    }
    return h;
}

function decodeThrown(
    holder: baml_bridge.cffi.v1.IBamlOutboundValue | null | undefined
): { value: unknown; className: string | undefined; message: string } {
    const className = unwrapUnionVariant(holder)?.classValue?.name ?? undefined;
    let value: unknown;
    try {
        value = holder ? decodeValueHolder(holder, getTypeMap()) : undefined;
    } catch {
        value = undefined;
    }
    let message = '';
    if (value != null && typeof value === 'object' && 'message' in (value as object)) {
        const m = (value as Record<string, unknown>).message;
        if (typeof m === 'string') message = m;
    }
    return { value, className, message };
}

function formatThrownMessage(kind: string, className: string, message: string, trace: string[]): string {
    const label = className || `baml.${kind}`;
    let text = `baml ${kind}: ${label}`;
    if (message) text += `: ${message}`;
    if (trace.length) text += '\n' + trace.map(l => '    ' + l).join('\n');
    return text;
}

function cancellationAbortError(message: string): BamlAbortError {
    return new BamlAbortError(message, {
        reason: new BamlCancelledError(message),
    });
}

function errorForClassName(formatted: string, detail: BamlErrorDetail): BamlError {
    switch (detail.className) {
        case 'baml.errors.InvalidArgument':
            return new BamlInvalidArgumentError(formatted, detail);
        case 'baml.errors.GenericSdkError':
        case 'baml.errors.CompilationError':
        case 'baml.errors.AccessError':
            return new BamlClientError(formatted, detail);
        default:
            return new BamlError(formatted, detail);
    }
}

export function decodeCallResult(data: Buffer | Uint8Array): unknown {
    const buf = data instanceof Buffer ? data : Buffer.from(data);
    const result = BamlOutboundResult.decode(buf);
    const pins: baml_bridge.cffi.v1.IBamlOutboundHandle[] = [];
    collectPins(result.ok, pins);
    collectPins(result.error?.value, pins);
    collectPins(result.panic?.value, pins);
    try {
        return decodeCallResultBody(result);
    } finally {
        releaseOwnership(pins);
    }
}

function decodeCallResultBody(result: baml_bridge.cffi.v1.BamlOutboundResult): unknown {
    switch (result.result) {
        case 'error': {
            const { value, className, message } = decodeThrown(result.error?.value);
            const trace = result.error?.trace ?? [];
            if (className === 'baml.errors.HostCallable' && value !== null && typeof value === 'object') {
                const handle = (value as Record<string, unknown>)._handle;
                const original = tryRehydrateHostValueByKey(handle);
                if (original !== undefined) {
                    throw original;
                }
            }
            const formatted = formatThrownMessage('error', className ?? '', message, trace);
            if (className === CANCELLED_PANIC_CLASS) {
                throw cancellationAbortError(formatted);
            }
            throw errorForClassName(formatted, { value, bamlTrace: trace, className });
        }
        case 'panic': {
            const panic = result.panic;
            const { value, className, message } = decodeThrown(panic?.value);
            const trace = panic?.trace ?? [];
            const formatted = formatThrownMessage('panic', className ?? '', message, trace);
            if (className === CANCELLED_PANIC_CLASS) {
                throw cancellationAbortError(formatted);
            }
            const fallback = new BamlPanic(
                formatted,
                { value, bamlTrace: trace, className },
            );
            if (panic?.isExitPanic) {
                handleExitPanic(Number(panic.exitCode ?? 0), fallback);
            }
            throw fallback;
        }
        case 'ok':
        default:
            return result.ok ? decodeValueHolder(result.ok, getTypeMap()) : null;
    }
}

export function makeHostCallableDispatch(userFn: (...args: unknown[]) => unknown) {
    return (callId: number, argsBytes: Buffer, execution?: object): void => {
        try {
            const completion = runHostCallback(callId, argsBytes, () => dispatchHostCallable(userFn, callId, argsBytes), execution, hostMarker(userFn)?.identity);
            if (completion) {
                void completion.catch((error) => completeHostCallLastResort(callId, error));
            }
        } catch (err) {
            completeHostCallLastResort(callId, err);
        }
    };
}

function dispatchHostCallable(userFn: (...args: unknown[]) => unknown, callId: number, argsBytes: Buffer): void | Promise<void> {
    try {
        let args: unknown[];
        try {
            const { positional, optional } = decodeHostCall(argsBytes);
            args = reshapeHostArgs(positional, optional);
        } catch (err) {
            sendHostCallableError(callId, err);
            return;
        }
        let result: unknown;
        try {
            result = userFn(...args);
        } catch (err) {
            observeHostCallbackResult(callId, true, err);
            sendHostCallableError(callId, err);
            return;
        }
        if (isPromiseLike(result)) {
            return Promise.resolve(result).then(
                (resolved) => { sendHostCallableResult(callId, resolved); },
                (err) => { observeHostCallbackResult(callId, true, err); sendHostCallableError(callId, err); }
            );
        } else {
            sendHostCallableResult(callId, result);
        }
    } catch (err) {
        completeHostCallLastResort(callId, err);
    }
}

function isPromiseLike(value: unknown): value is PromiseLike<unknown> {
    return (
        value != null &&
        (typeof value === 'object' || typeof value === 'function') &&
        typeof (value as { then?: unknown }).then === 'function'
    );
}

function sendHostCallableResult(callId: number, value: unknown): void {
    let outcome: string;
    try {
        outcome = completeHostCallValue(callId, value);
    } catch (err) {
        observeHostCallbackResult(callId, true, err);
        sendHostCallableError(callId, err);
        return;
    }
    observeHostCallbackResult(callId, outcome !== 'ok', value);
}

function sendHostCallableError(callId: number, err: unknown): void {
    try {
        if (err instanceof BamlError && err.value != null) {
            try {
                completeHostCallThrow(callId, err.value, err instanceof BamlPanic);
                return;
            } catch {
            }
        }

        const { className, message, stack } = describeError(err);
        const handleKey = registerHostOpaque(err);
        try {
            completeHostCallRaised(callId, className, message, stack, handleKey);
        } catch (innerErr) {
            releaseHostOpaque(handleKey);
            throw innerErr;
        }
    } catch (innerErr) {
        completeHostCallLastResort(callId, innerErr);
    }
}

function completeHostCallLastResort(callId: number, err: unknown): void {
    try {
        completeHostCallBridgeFailure(
            callId,
            `host callable dispatch failed and the error could not be reported: ${safeStringify(err)}`,
        );
    } catch (innerErr) {
        console.error(
            'BAML internal: last-resort host-call completion failed; call will hang.',
            innerErr,
        );
    }
}

function safeStringify(err: unknown): string {
    try {
        return String(err);
    } catch {
        return '<unstringifiable error>';
    }
}

function describeError(err: unknown): { className: string; message: string; stack: string | undefined } {
    if (err instanceof Error) {
        const rawName = err.name;
        const rawMessage = err.message;
        const rawStack = err.stack;
        return {
            className: typeof rawName === 'string' && rawName.length > 0
                ? rawName
                : err.constructor.name || 'Error',
            message: typeof rawMessage === 'string' && rawMessage.length > 0
                ? rawMessage
                : safeStringify(err),
            stack: rawStack == null
                ? undefined
                : typeof rawStack === 'string'
                    ? rawStack
                    : safeStringify(rawStack),
        };
    }
    if (err != null && typeof err === 'object') {
        const ctor = (err as { constructor?: { name?: string } }).constructor;
        const rawName = ctor?.name;
        const className = typeof rawName === 'string' && rawName.length > 0 && rawName !== 'Object'
            ? rawName
            : 'Error';
        return { className, message: safeStringify(err), stack: undefined };
    }
    return { className: 'Error', message: safeStringify(err), stack: undefined };
}
