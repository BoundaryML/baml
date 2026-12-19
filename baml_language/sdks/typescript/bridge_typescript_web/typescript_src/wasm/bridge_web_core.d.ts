/* eslint-disable */

export class CancellationWatch {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
}

export function _encodeWebInbound(value: any, name?: string | null): Uint8Array;

export function _testHandleTableEntryCount(): number;

export function _testWebFireHostRelease(key: bigint): void;

export function _testWebHostReleaseCallbackInstalled(): boolean;

export function _testWebHostValueCount(): number;

export function _testWebHostValueRegistered(key: bigint): boolean;

export function _testWebInFlightHostCallCount(): number;

export function _testWebMissingHostCallableError(key: bigint): Promise<string>;

export function _testWebSyncPendingHostCallableError(key: bigint): string;

export function callFunction(encoded_args: Uint8Array, kwargs: any, cancel: any): Promise<any>;

export function callFunctionSync(encoded_args: Uint8Array, kwargs: any, cancel: any): Uint8Array;

export function cancelFunctionCall(call_id: bigint): boolean;

export function cloneHandle(key: bigint): bigint;

export function cloneOutboundValue(wire: Uint8Array): Uint8Array;

export function completeHostCall(call_id: number, content: Uint8Array): boolean;

export function completeWebHostCallBridgeFailure(call_id: number, message: string): boolean;

export function completeWebHostCallRaised(call_id: number, class_name: string, message: string, stack: string | null | undefined, handle: string): boolean;

export function completeWebHostCallThrow(call_id: number, value: any, is_panic: boolean): boolean;

export function completeWebHostCallValue(call_id: number, value: any): string;

export function configureWebSysops(fetch_key: bigint, read_file_sync_key: bigint): void;

export function configureWorkerdRuntime(): void;

export function getBridgeRuntimeVersion(): string;

export function getToolchainVersion(): string;

export function getVersion(): string;

export function init(): void;

export function invocationClockNs(call_id: bigint): bigint;

export function invocationContext(key: bigint): Uint8Array;

export function invocationProtocolVersion(): number;

export function isInvocationCancelled(key: bigint): boolean;

export function mediaBase64(key: bigint, handle_type: number): string;

export function mediaFromBase64(media_kind_value: number, base64: string, mime_type?: string | null): bigint;

export function mediaFromFileBytes(media_kind_value: number, file: string, content: Uint8Array, mime_type?: string | null): bigint;

export function mediaFromFileContent(media_kind_value: number, file: string, base64: string, mime_type?: string | null): bigint;

export function mediaFromUrl(media_kind_value: number, url: string, mime_type?: string | null): bigint;

export function mediaMimeType(key: bigint, handle_type: number): string | undefined;

export function mediaName(key: bigint, handle_type: number): string | undefined;

export function mediaUrl(key: bigint, handle_type: number): string | undefined;

export function mintHostValueKey(): bigint;

export function mintWebHostValueKey(): bigint;

export function newFunctionCall(): bigint;

export function registerHostAdapter(adapter: object): void;

export function registerHostCallable(callable: Function): bigint;

export function registerHostCancelCallback(callback: Function): boolean;

export function registerHostValueReleaseCallback(callback: Function): boolean;

export function registerProgramDescriptor(descriptor?: string | null): void;

export function registerWebHostCallable(callable: Function): bigint;

export function registerWebHostCancelCallback(callback: Function): boolean;

export function registerWebHostValueReleaseCallback(callback: Function): boolean;

export function releaseFunctionCall(call_id: bigint): boolean;

export function releaseHandle(key: bigint): boolean;

export function releaseWebHostValue(key: bigint): boolean;

export function seedMediaHandle(): bigint;

export function sendWebHostValueAgain(key: bigint): void;

export function shutdownRuntime(): Promise<void>;

export function stageRuntimeBytecode(bytecode: any, embedded_baml_toml?: string | null): void;

export function stageRuntimeSources(root_path: string, files: any): void;

export function traceSelection(call_id: bigint, key: bigint): Array<any>;

export function watchInvocationCancellation(key: bigint, callback: Function): CancellationWatch;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly _testWebFireHostRelease: (a: bigint) => void;
    readonly _testWebHostReleaseCallbackInstalled: () => number;
    readonly _testWebHostValueCount: () => number;
    readonly _testWebHostValueRegistered: (a: bigint) => number;
    readonly _testWebInFlightHostCallCount: () => number;
    readonly _testWebMissingHostCallableError: (a: bigint) => any;
    readonly _testWebSyncPendingHostCallableError: (a: bigint) => [number, number];
    readonly completeWebHostCallBridgeFailure: (a: number, b: number, c: number) => number;
    readonly completeWebHostCallRaised: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number) => [number, number, number];
    readonly configureWebSysops: (a: bigint, b: bigint) => [number, number];
    readonly mintWebHostValueKey: () => bigint;
    readonly registerWebHostCallable: (a: any) => bigint;
    readonly registerWebHostCancelCallback: (a: any) => number;
    readonly registerWebHostValueReleaseCallback: (a: any) => number;
    readonly releaseWebHostValue: (a: bigint) => number;
    readonly sendWebHostValueAgain: (a: bigint) => [number, number];
    readonly cancelFunctionCall: (a: bigint) => number;
    readonly configureWorkerdRuntime: () => void;
    readonly getBridgeRuntimeVersion: () => [number, number];
    readonly getToolchainVersion: () => [number, number];
    readonly getVersion: () => [number, number];
    readonly init: () => void;
    readonly invocationClockNs: (a: bigint) => [bigint, number, number];
    readonly invocationProtocolVersion: () => number;
    readonly newFunctionCall: () => [bigint, number, number];
    readonly releaseFunctionCall: (a: bigint) => number;
    readonly mediaBase64: (a: bigint, b: number) => [number, number, number, number];
    readonly mediaFromBase64: (a: number, b: number, c: number, d: number, e: number) => [bigint, number, number];
    readonly mediaFromFileBytes: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [bigint, number, number];
    readonly mediaFromFileContent: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [bigint, number, number];
    readonly mediaFromUrl: (a: number, b: number, c: number, d: number, e: number) => [bigint, number, number];
    readonly mediaMimeType: (a: bigint, b: number) => [number, number, number, number];
    readonly mediaName: (a: bigint, b: number) => [number, number, number, number];
    readonly mediaUrl: (a: bigint, b: number) => [number, number, number, number];
    readonly callFunction: (a: number, b: number, c: any, d: any) => [number, number, number];
    readonly callFunctionSync: (a: number, b: number, c: any, d: any) => [number, number, number, number];
    readonly shutdownRuntime: () => any;
    readonly stageRuntimeBytecode: (a: any, b: number, c: number) => [number, number];
    readonly stageRuntimeSources: (a: number, b: number, c: any) => [number, number];
    readonly __wbg_cancellationwatch_free: (a: number, b: number) => void;
    readonly cloneOutboundValue: (a: number, b: number) => [number, number, number, number];
    readonly invocationContext: (a: bigint) => [number, number, number, number];
    readonly isInvocationCancelled: (a: bigint) => [number, number, number];
    readonly traceSelection: (a: bigint, b: bigint) => [number, number, number];
    readonly watchInvocationCancellation: (a: bigint, b: any) => [number, number, number];
    readonly _testHandleTableEntryCount: () => [number, number, number];
    readonly cloneHandle: (a: bigint) => [bigint, number, number];
    readonly releaseHandle: (a: bigint) => number;
    readonly seedMediaHandle: () => [bigint, number, number];
    readonly _encodeWebInbound: (a: any, b: number, c: number) => [number, number, number, number];
    readonly completeWebHostCallThrow: (a: number, b: any, c: number) => [number, number, number];
    readonly completeWebHostCallValue: (a: number, b: any) => [number, number, number, number];
    readonly registerHostAdapter: (a: any) => void;
    readonly registerProgramDescriptor: (a: number, b: number) => [number, number];
    readonly completeHostCall: (a: number, b: number, c: number) => number;
    readonly mintHostValueKey: () => bigint;
    readonly registerHostCallable: (a: any) => bigint;
    readonly registerHostCancelCallback: (a: any) => number;
    readonly registerHostValueReleaseCallback: (a: any) => number;
    readonly cancel_function_call: (a: bigint) => number;
    readonly new_function_call: () => bigint;
    readonly release_function_call: (a: bigint) => number;
    readonly free_buffer: (a: number) => void;
    readonly wasm_bindgen_d111f01290b9b4d6___convert__closures_____invoke___wasm_bindgen_d111f01290b9b4d6___JsValue__core_f0fd674eaa06beef___result__Result_____wasm_bindgen_d111f01290b9b4d6___JsError___true_: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen_d111f01290b9b4d6___convert__closures_____invoke___js_sys_738bc4453a2434d1___Function_fn_wasm_bindgen_d111f01290b9b4d6___JsValue_____wasm_bindgen_d111f01290b9b4d6___sys__Undefined___js_sys_738bc4453a2434d1___Function_fn_wasm_bindgen_d111f01290b9b4d6___JsValue_____wasm_bindgen_d111f01290b9b4d6___sys__Undefined_______true_: (a: number, b: number, c: any, d: any) => void;
    readonly wasm_bindgen_d111f01290b9b4d6___convert__closures_____invoke___wasm_bindgen_d111f01290b9b4d6___JsValue______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d111f01290b9b4d6___convert__closures_____invoke___bool__true_: (a: number, b: number) => number;
    readonly wasm_bindgen_d111f01290b9b4d6___convert__closures_____invoke_______true_: (a: number, b: number) => void;
    readonly __wbindgen_exn_store_command_export: (a: number) => void;
    readonly __externref_table_alloc_command_export: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_malloc_command_export: (a: number, b: number) => number;
    readonly __wbindgen_realloc_command_export: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_destroy_closure_command_export: (a: number, b: number) => void;
    readonly __externref_table_dealloc_command_export: (a: number) => void;
    readonly __wbindgen_free_command_export: (a: number, b: number, c: number) => void;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
