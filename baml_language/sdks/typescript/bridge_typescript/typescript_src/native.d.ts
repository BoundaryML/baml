/* eslint-disable */
export declare class _HostExecution {
  abandon(): void
  finish(outcome: string, value?: string | undefined | null): void
}
export type HostExecution = _HostExecution

export declare class _HostMarker {

}
export type HostMarker = _HostMarker

export declare class BamlAudio {
  static fromUrl(url: string, mimeType?: string | undefined | null): BamlAudio
  static fromFileContent(file: string, base64: string, mimeType?: string | undefined | null): BamlAudio
  static fromBase64(base64: string, mimeType?: string | undefined | null): BamlAudio
  url(): string | null
  name(): string | null
  base64(): string
  mimeType(): string | null
  static _fromHandle(handle: BamlHandle): BamlAudio
  _toHandle(): BamlHandle
}

export declare class BamlHandle {
  constructor(key: HandleKey, handleType: number)
  get key(): HandleKey
  get handleType(): number
  clone(): BamlHandle
  _cloneKeyForWire(): HandleKey
  get isHostValue(): boolean
}

export declare class BamlImage {
  static fromUrl(url: string, mimeType?: string | undefined | null): BamlImage
  static fromFileContent(file: string, base64: string, mimeType?: string | undefined | null): BamlImage
  static fromBase64(base64: string, mimeType?: string | undefined | null): BamlImage
  url(): string | null
  name(): string | null
  base64(): string
  mimeType(): string | null
  static _fromHandle(handle: BamlHandle): BamlImage
  _toHandle(): BamlHandle
}

export declare class BamlPdf {
  static fromUrl(url: string, mimeType?: string | undefined | null): BamlPdf
  static fromFileContent(file: string, base64: string, mimeType?: string | undefined | null): BamlPdf
  static fromBase64(base64: string, mimeType?: string | undefined | null): BamlPdf
  url(): string | null
  name(): string | null
  base64(): string
  mimeType(): string | null
  static _fromHandle(handle: BamlHandle): BamlPdf
  _toHandle(): BamlHandle
}

export declare class BamlRuntime {
  static initializeRuntime(rootPath: string, files: Record<string, string>): BamlRuntime
  static initializeRuntimeFromBlob(bytecode: string | Buffer, embeddedBamlToml?: string | undefined | null): BamlRuntime
  callFunctionSync(argsProto: Buffer, kwargs?: object | undefined | null, cancel?: unknown | undefined | null): Buffer
  callFunction(argsProto: Buffer, kwargs?: object | undefined | null, cancel?: unknown | undefined | null): Promise<Buffer>
}

export declare class BamlVideo {
  static fromUrl(url: string, mimeType?: string | undefined | null): BamlVideo
  static fromFileContent(file: string, base64: string, mimeType?: string | undefined | null): BamlVideo
  static fromBase64(base64: string, mimeType?: string | undefined | null): BamlVideo
  url(): string | null
  name(): string | null
  base64(): string
  mimeType(): string | null
  static _fromHandle(handle: BamlHandle): BamlVideo
  _toHandle(): BamlHandle
}

export declare function _beginHostInvocation(marker: HostMarker, inherited: BamlHandle | undefined | null, caller: HostCallSite, inputs?: string | undefined | null): [_HostExecution, BamlHandle, Buffer]

export declare function _defineHostMarker(definition: HostDefinition, options?: BamlHandle | undefined | null): _HostMarker

export declare function _discardHostCallArgs(args: Buffer): void

export declare function _encodeInbound(value: unknown, name?: string | undefined | null): Buffer

export declare function _finishHostCallExecution(execution: object): void

export declare function _getHostCallOrigin(callId: number): string | null

export declare function _handleRefcount(key: HandleKey): number | null

export declare function _hostCaptureRequested(execution: object, outcome: string): boolean

export declare function _hostInvocationFrame(execution: object): [BamlHandle, Buffer]

export declare function _hostValueCount(): number

export declare function _hostValueRegistered(key: HandleKey): boolean

export declare function _invocationContext(handle?: BamlHandle | undefined | null): Buffer

export declare function _isInvocationCancelled(handle: BamlHandle): boolean

export declare function _liveHandleCount(): number

export declare function _recordHostCallResult(execution: object, outcome: string, value?: string): void

export declare function _releaseWireHandle(key: HandleKey): void

export declare function _seedHeapHandle(slabKey: number): [HandleKey, number]

export declare function _seedMediaHandle(): [HandleKey, number]

export declare function _startHostCallExecution(execution: object): string | null

export declare function _traceSelection(handle: BamlHandle, callId: string): [Buffer, BamlHandle | undefined | null]

export declare function _validateHostOptions(options?: BamlHandle | undefined | null): Array<boolean>

export declare function _watchInvocationCancellation(handle: BamlHandle, callback: () => void): object

export declare function cancelFunctionCall(callId: string): boolean

export declare function completeHostCallBridgeFailure(callId: number, message: string): void

export declare function completeHostCallRaised(callId: number, className: string, message: string, stack: string | undefined | null, handle: HandleKey): void

export declare function completeHostCallThrow(callId: number, value: unknown, isPanic: boolean): void

export declare function completeHostCallValue(callId: number, value: unknown): string

export declare function getBridgeRuntimeVersion(): string

export declare function getRuntime(): BamlRuntime

export declare function getToolchainVersion(): string

export declare function getVersion(): string

export interface HandleKey {
  low: number
  high: number
}

export interface HostCallSite {
  sourceFile: string
  line: number
}

export interface HostDefinition {
  module: string
  qualifiedName: string
  sourceFile: string
  definitionLine: number
  wrapperLine: number
  displayName: string
}

export declare function invocationClockNs(callId: string): string

export declare function mintHostValueKey(): HandleKey

export declare function newFunctionCall(): string

export declare function registerHostAdapter(adapter: object): void

export declare function registerHostValueReleaseCallback(callback: (key: HandleKey) => void): void

export declare function registerProgramDescriptor(descriptor?: string | undefined | null): void

export declare function registerUnhandledSpawnErrorCallback(callback: (errorBytes: Buffer, cancelled: boolean) => void): void

export declare function releaseFunctionCall(callId: string): boolean

export declare function releaseHostValueKey(key: HandleKey): void

export declare function shutdownRuntime(): Promise<void>
