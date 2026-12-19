import './bridge_path.js';
import {
    BamlRuntime,
    BamlHandle,
    cancelFunctionCall as nativeCancelFunctionCall,
    newFunctionCall as nativeNewFunctionCall,
} from './native.js';
import { encodeCallArgs, decodeCallResult, hostAdapter } from './proto.js';
import { registerHostAdapter } from './native.js';
import { installShutdownOnExit } from './exit_hook.js';

registerHostAdapter(hostAdapter);
import { wrapNativeError } from './errors.js';
import { attachInvocation } from './call_context.js';
import './media.js';

export {
    BamlRuntime,
    BamlHandle,
    getRuntime,
    getBridgeRuntimeVersion,
    getToolchainVersion,
    getVersion,
} from './native.js';
export { shutdownRuntime } from './native.js';
export { _seedMediaHandle } from './native.js';
export { BamlImage, BamlAudio, BamlVideo, BamlPdf } from './native.js';
export { BamlStream } from './stream.js';
export { BamlFunctionSpec } from './function_spec.js';
export type { BamlFunctionSpecBuildRequestOptions, BamlFunctionSpecCallOptions } from './function_spec.js';
export { BamlPrompt, BamlReference, encodeCallArgs, decodeCallResult } from './proto.js';
export type { BamlPromptCallOptions, BamlPromptMessage } from './proto.js';
export { BamlTypeMap, setTypeMap, getTypeMap } from './typemap.js';
export { defineFunction, defineInstanceFunction, UNSET } from './define_function.js';
export type { GenericParams } from './define_function.js';
export { BamlType, Never, lowerTypeToWireTy, reflectType } from './wire_ty.js';
export type { BamlTypeMetadata, BamlTypeToken, BamlPrimitiveToken, BamlClassCtor, BamlInterfaceToken } from './wire_ty.js';

export function initializeRuntime(srcDir: string, files: Record<string, string>): void {
    BamlRuntime.initializeRuntime(srcDir, files);
}

export function initializeRuntimeFromBlob(bytecode: string | Buffer | Uint8Array, embeddedBamlToml?: string): void {
    BamlRuntime.initializeRuntimeFromBlob(
        typeof bytecode === "string" ? bytecode : Buffer.from(bytecode),
        embeddedBamlToml,
    );
}
export {
    BamlAbortError,
    BamlError,
    BamlInvalidArgumentError,
    BamlClientError,
    BamlCancelledError,
    BamlPanic,
    wrapNativeError,
} from './errors.js';

export function newFunctionCall(): bigint {
    return BigInt(nativeNewFunctionCall());
}

export function cancelFunctionCall(callId: bigint): boolean {
    return nativeCancelFunctionCall(callId.toString());
}

import './unhandled_spawn.js';

export class FunctionResult {
    private _value: unknown;

    constructor(value: unknown) {
        this._value = value;
    }

    result(): unknown {
        return this._value;
    }

    toString(): string {
        return `FunctionResult(${JSON.stringify(this._value)})`;
    }
}

export function callFunctionSync(
    rt: BamlRuntime,
    functionName: string,
    kwargs: Record<string, unknown>,
    baml?: InvocationOptions | null,
): FunctionResult {
    const callId = newFunctionCall();
    const encoded = encodeCallArgs(kwargs, { syncMode: true, callId, functionName, baml });
    const callCtxBinding = attachInvocation(encoded.bytes, callId);
    try {
        let resultBytes: Buffer;
        try {
            resultBytes = rt.callFunctionSync(encoded.bytes, encoded.kwargs, encoded.cancel);
        } catch (err) {
            throw wrapNativeError(err);
        }
        return new FunctionResult(decodeCallResult(resultBytes));
    } finally {
        callCtxBinding.detach();
    }
}

export async function callFunction(
    rt: BamlRuntime,
    functionName: string,
    kwargs: Record<string, unknown>,
    baml?: InvocationOptions | null,
): Promise<FunctionResult> {
    const callId = newFunctionCall();
    const encoded = encodeCallArgs(kwargs, { callId, functionName, baml });
    const callCtxBinding = attachInvocation(encoded.bytes, callId);
    try {
        let resultBytes: Buffer;
        try {
            resultBytes = await rt.callFunction(encoded.bytes, encoded.kwargs, encoded.cancel);
        } catch (err) {
            throw wrapNativeError(err);
        }
        return new FunctionResult(decodeCallResult(resultBytes));
    } finally {
        callCtxBinding.detach();
    }
}

installShutdownOnExit();

export { current as _currentExecutionContext, ExecutionContext as _ExecutionContext, currentContext as _currentTraceContext, currentContextAsync as _currentTraceContextAsync, currentCancelToken as _currentCancelToken, withExecutionContext as _withExecutionContext } from './execution_context.js';
export { invoke as _invoke, invokeSync as _invokeSync } from './invocation.js';
export { instrument as _instrument, TraceUsageError } from './instrumentation.js';
export { registerCapture, captureFor } from './host_capture.js';
import type { InvocationOptions } from './invocation.js';
