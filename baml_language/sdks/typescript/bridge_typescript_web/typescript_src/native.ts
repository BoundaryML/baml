import initWasm, {
  callFunction as callWasmFunction,
  callFunctionSync as callWasmFunctionSync,
  cancelFunctionCall as cancelWasmFunctionCall,
  cloneHandle as cloneWasmHandle,
  completeWebHostCallBridgeFailure,
  completeWebHostCallRaised,
  completeWebHostCallThrow,
  completeWebHostCallValue,
  configureWebSysops,
  getBridgeRuntimeVersion as getWasmBridgeRuntimeVersion,
  getToolchainVersion as getWasmToolchainVersion,
  getVersion as getWasmVersion,
  mediaBase64 as mediaWasmBase64,
  mediaFromBase64 as mediaWasmFromBase64,
  mediaFromFileBytes as mediaWasmFromFileBytes,
  mediaFromFileContent as mediaWasmFromFileContent,
  mediaFromUrl as mediaWasmFromUrl,
  mediaMimeType as mediaWasmMimeType,
  mediaName as mediaWasmName,
  mediaUrl as mediaWasmUrl,
  mintWebHostValueKey,
  newFunctionCall as newWasmFunctionCall,
  releaseFunctionCall as releaseWasmFunctionCall,
  invocationClockNs as invocationWasmClockNs,
  registerWebHostCancelCallback,
  traceSelection as wasmTraceSelection,
  invocationContext as wasmInvocationContext,
  cloneOutboundValue as wasmCloneOutboundValue,
  watchInvocationCancellation as wasmWatchInvocationCancellation,
  isInvocationCancelled as wasmIsInvocationCancelled,
  registerHostAdapter as registerWasmHostAdapter,
  registerProgramDescriptor as registerWasmProgramDescriptor,
  registerWebHostCallable,
  registerWebHostValueReleaseCallback,
  releaseHandle as releaseWasmHandle,
  releaseWebHostValue,
  sendWebHostValueAgain,
  _testWebHostValueCount,
  _testWebHostValueRegistered,
  seedMediaHandle as seedWasmMediaHandle,
  shutdownRuntime as shutdownWasmRuntime,
  stageRuntimeBytecode,
  stageRuntimeSources,
} from "./wasm/bridge_web_core.js";
import { baml_bridge } from "./shared/proto/baml_cffi.js";
import { BamlClientError, wrapNativeError } from "./shared/errors.js";
await initWasm();

interface WebFetchCall {
  method: string;
  url: string;
  headers: Array<[string, string]>;
  body: Uint8Array;
  timeoutNanos: bigint;
}

export type WebFetchResult =
  | { kind: "ok"; statusCode: number; url: string; headers: Array<[string, string]>; body: Uint8Array }
  | { kind: "io"; message: string }
  | { kind: "timeout"; message: string };

type WebReadFileResult =
  | { kind: "ok"; bytes: Uint8Array }
  | { kind: "io"; message: string }
  | { kind: "unavailable"; message: string };

type ReadFileSync = (path: string) => Uint8Array;
type HostCallableDispatchFactory = (callable: (...args: unknown[]) => unknown) => (callId: number, payload: Uint8Array) => void;

let readFileSyncImpl: ReadFileSync | undefined;
let hostCallableDispatchFactory: HostCallableDispatchFactory | undefined;
let webSysopKeys: { fetch: bigint; readFileSync: bigint } | undefined;

export function installReadFileSync(impl: ReadFileSync): void {
  readFileSyncImpl = impl;
}

export function installHostCallableDispatchFactory(factory: HostCallableDispatchFactory): void {
  hostCallableDispatchFactory = factory;
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function parseFetchCall(value: unknown): WebFetchCall {
  if (value === null || typeof value !== "object") throw new TypeError("fetch call must be an object");
  const call = value as Partial<WebFetchCall>;
  if (typeof call.method !== "string") throw new TypeError("fetch method must be a string");
  if (typeof call.url !== "string") throw new TypeError("fetch URL must be a string");
  if (!(call.body instanceof Uint8Array)) throw new TypeError("fetch body must be bytes");
  if (typeof call.timeoutNanos !== "bigint" || call.timeoutNanos < 0n) throw new TypeError("fetch timeoutNanos must be a non-negative bigint");
  if (!Array.isArray(call.headers) || !call.headers.every((pair) => Array.isArray(pair) && pair.length === 2 && typeof pair[0] === "string" && typeof pair[1] === "string")) {
    throw new TypeError("fetch headers must be string pairs");
  }
  return call as WebFetchCall;
}

function isCredentialHeaderName(name: string): boolean {
  return /^(authorization|proxy-authorization|cookie)$|(^|[-_])(auth|token|key|secret|cookie)($|[-_])/i.test(
    name,
  );
}

function isLoopbackHostUrl(url: URL): boolean {
  const h = url.hostname.toLowerCase().replace(/\.$/, "");
  return (
    h === "localhost" ||
    h === "::1" ||
    h === "[::1]" ||
    /^\[?::ffff:7f[0-9a-f]{2}:[0-9a-f]{1,4}\]?$/.test(h) ||
    /^127(?:\.\d{1,3}){3}$/.test(h)
  );
}

function isLocalListenerHostUrl(url: URL): boolean {
  if (isLoopbackHostUrl(url)) return true;
  const h = url.hostname.toLowerCase();
  return (
    h === "0.0.0.0" ||
    h === "::" ||
    h === "[::]" ||
    h === "::ffff:0:0" ||
    h === "[::ffff:0:0]"
  );
}

function isLinkLocalMetadataHostUrl(url: URL): boolean {
  const h = url.hostname.toLowerCase();
  return (
    h === "169.254.169.254" ||
    h === "169.254.170.2" ||
    h === "169.254.170.23" ||
    h === "::ffff:a9fe:a9fe" ||
    h === "[::ffff:a9fe:a9fe]" ||
    h === "::ffff:a9fe:aa02" ||
    h === "[::ffff:a9fe:aa02]" ||
    h === "::ffff:a9fe:aa17" ||
    h === "[::ffff:a9fe:aa17]" ||
    h === "fd00:ec2::23" ||
    h === "[fd00:ec2::23]" ||
    h === "fd00:ec2::254" ||
    h === "[fd00:ec2::254]"
  );
}

async function webFetch(value: unknown): Promise<WebFetchResult> {
  let call: WebFetchCall;
  try {
    call = parseFetchCall(value);
  } catch (error) {
    return { kind: "io", message: errorMessage(error) };
  }

  const controller = new AbortController();
  let timedOut = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  if (call.timeoutNanos > 0n) {
    const timeoutMillis = (call.timeoutNanos + 999_999n) / 1_000_000n;
    const maximumTimerMillis = 2_147_483_647n;
    timer = setTimeout(() => {
      timedOut = true;
      controller.abort();
    }, Number(timeoutMillis > maximumTimerMillis ? maximumTimerMillis : timeoutMillis));
  }

  try {
    let method = call.method.toUpperCase();
    let requestBody =
      method === "GET" || method === "HEAD" || call.body.length === 0 ? undefined : new Uint8Array(call.body);
    let headers: Array<[string, string]> = call.headers.map(([k, v]) => [k, v]);
    // Inspect redirects manually for HTTPS requests (to block HTTPS->HTTP
    // downgrades before a cleartext hop is sent), any request carrying
    // credential headers (standard or custom), loopback/metadata endpoints,
    // and OAuth form POSTs.
    const hadCredentialHeader = headers.some(([k]) => isCredentialHeaderName(k));
    const isFormPost =
      method === "POST" &&
      headers.some(
        ([k, v]) =>
          k.toLowerCase() === "content-type" && v.toLowerCase().includes("application/x-www-form-urlencoded"),
      );
    let currentUrl = call.url;
    let initialOrigin: string | null = null;
    let initialHttps = false;
    let initialLoopbackOrMetadata = false;
    try {
      const parsed = new URL(currentUrl);
      initialOrigin = parsed.origin;
      initialHttps = parsed.protocol === "https:";
      initialLoopbackOrMetadata = isLocalListenerHostUrl(parsed) || isLinkLocalMetadataHostUrl(parsed);
    } catch {
      // Leave malformed URLs to fetch so it surfaces the host error.
    }

    const needsManualRedirect =
      initialHttps || hadCredentialHeader || initialLoopbackOrMetadata || isFormPost;

    let response: Response;
    if (!needsManualRedirect) {
      response = await globalThis.fetch(currentUrl, {
        method,
        headers: new Headers(headers),
        body: requestBody,
        signal: controller.signal,
        redirect: "follow",
      });
    } else {
      for (let redirects = 0; ; redirects++) {
        response = await globalThis.fetch(currentUrl, {
          method,
          headers: new Headers(headers),
          body: requestBody,
          signal: controller.signal,
          redirect: "manual",
        });
        if (response.type === "opaqueredirect") {
          const canBrowserFollow =
            !hadCredentialHeader &&
            !initialLoopbackOrMetadata &&
            !isFormPost &&
            (method === "GET" || method === "HEAD");
          if (!canBrowserFollow) {
            await response.body?.cancel().catch(() => {});
            throw new Error("refused opaque redirect on credentialed or sensitive request");
          }
          await response.body?.cancel().catch(() => {});
          response = await globalThis.fetch(currentUrl, {
            method,
            headers: new Headers(headers),
            signal: controller.signal,
            redirect: "follow",
          });
          if (initialHttps && response.url) {
            try {
              if (new URL(response.url).protocol === "http:") {
                await response.body?.cancel().catch(() => {});
                throw new Error("refused HTTPS-to-HTTP redirect");
              }
            } catch (error) {
              if (error instanceof Error && error.message === "refused HTTPS-to-HTTP redirect") {
                throw error;
              }
            }
          }
          break;
        }
        const isRedirect =
          response.status === 301 ||
          response.status === 302 ||
          response.status === 303 ||
          response.status === 307 ||
          response.status === 308;
        const location = isRedirect ? response.headers.get("location") : null;
        if (location === null) break;
        if (redirects >= 20) {
          await response.body?.cancel().catch(() => {});
          throw new Error("too many redirects");
        }
        await response.body?.cancel().catch(() => {});
        const currentParsed = new URL(currentUrl);
        const nextUrl = new URL(location, currentUrl);
        if (currentParsed.protocol === "https:" && nextUrl.protocol === "http:") {
          throw new Error("refused HTTPS-to-HTTP redirect");
        }
        if (initialOrigin !== null && nextUrl.origin !== initialOrigin) {
          headers = headers.filter(([k]) => !isCredentialHeaderName(k));
        }
        if (
          (response.status === 303 && method !== "GET" && method !== "HEAD") ||
          ((response.status === 301 || response.status === 302) && method === "POST")
        ) {
          method = "GET";
          requestBody = undefined;
          headers = headers.filter(
            ([k]) =>
              ![
                "content-length",
                "content-type",
                "content-encoding",
                "content-language",
                "content-location",
              ].includes(k.toLowerCase()),
          );
        }
        if (
          currentParsed.protocol === "http:" &&
          nextUrl.protocol === "http:" &&
          isLinkLocalMetadataHostUrl(currentParsed) &&
          !isLoopbackHostUrl(nextUrl) &&
          !isLinkLocalMetadataHostUrl(nextUrl)
        ) {
          throw new Error("refused redirect from link-local metadata endpoint to non-allowlisted HTTP host");
        }
        if (
          currentParsed.protocol === "http:" &&
          nextUrl.protocol === "http:" &&
          isLocalListenerHostUrl(currentParsed) &&
          nextUrl.origin !== currentParsed.origin &&
          !isLoopbackHostUrl(nextUrl)
        ) {
          throw new Error("refused loopback-HTTP redirect to non-loopback HTTP host");
        }
        currentUrl = nextUrl.toString();
      }
    }
    const body = new Uint8Array(await response.arrayBuffer());
    return {
      kind: "ok",
      statusCode: response.status,
      url: response.url || currentUrl,
      headers: Array.from(response.headers.entries()),
      body,
    };
  } catch (error) {
    return timedOut
      ? { kind: "timeout", message: `HTTP request timed out: ${errorMessage(error)}` }
      : { kind: "io", message: `HTTP request failed: ${errorMessage(error)}` };
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
}

export function _testWebFetch(value: unknown): Promise<WebFetchResult> {
  return webFetch(value);
}

function webReadFileSync(path: unknown): WebReadFileResult {
  if (typeof path !== "string") return { kind: "io", message: "readFileSync path must be a string" };
  if (!readFileSyncImpl) return { kind: "unavailable", message: "fs.readFileSync is not available in this JavaScript runtime" };
  try {
    const value = readFileSyncImpl(path);
    const bytes = new Uint8Array(value.byteLength);
    bytes.set(new Uint8Array(value.buffer, value.byteOffset, value.byteLength));
    return { kind: "ok", bytes };
  } catch (error) {
    return { kind: "io", message: `readFileSync failed for ${path}: ${errorMessage(error)}` };
  }
}

/**
 * The bytes of `file`, read now with the installed `readFileSync`: this
 * module has no file system of its own. A media value holds content, never
 * a path.
 */
function readMediaFile(file: string, operation: string): Uint8Array {
  if (!readFileSyncImpl) {
    throw new Error(
      `${operation}: fs.readFileSync is not available in this JavaScript runtime; read the file yourself and use fromFileContent`,
    );
  }
  try {
    return readFileSyncImpl(file);
  } catch (error) {
    throw new Error(`${operation}: media file ${JSON.stringify(file)} could not be read: ${errorMessage(error)}`);
  }
}

function mediaFromFile(kind: number, file: string, mimeType: string | null | undefined): bigint {
  return mediaWasmFromFileBytes(kind, file, readMediaFile(file, "fromFile"), mimeType ?? undefined);
}

function ensureWebSysopsConfigured(): void {
  if (!hostCallableDispatchFactory) throw new Error("Web HOST_VALUE_CALLABLE dispatch is not installed");
  if (!webSysopKeys) {
    webSysopKeys = {
      fetch: registerWebHostCallable(hostCallableDispatchFactory(webFetch)),
      readFileSync: registerWebHostCallable(hostCallableDispatchFactory(webReadFileSync)),
    };
  }
  configureWebSysops(webSysopKeys.fetch, webSysopKeys.readFileSync);
}

export interface HandleKey { low: number; high: number; }

function keyToBigint(key: HandleKey): bigint {
  if (!Number.isInteger(key.low) || !Number.isInteger(key.high)) {
    throw new TypeError("BamlHandle key halves must be 32-bit integers");
  }
  return (BigInt(key.high >>> 0) << 32n) | BigInt(key.low >>> 0);
}

function keyFromBigint(value: bigint): HandleKey {
  const normalized = BigInt.asUintN(64, value);
  return {
    low: Number(BigInt.asIntN(32, normalized)),
    high: Number(BigInt.asIntN(32, normalized >> 32n)),
  };
}

// Keep in sync with baml_handle.proto and baml_outbound.proto.
const HANDLE_FUNCTION_REF = 5;
const HANDLE_MEDIA_IMAGE = 6;
const HANDLE_MEDIA_AUDIO = 7;
const HANDLE_MEDIA_VIDEO = 8;
const HANDLE_MEDIA_PDF = 9;
const HANDLE_HOST_VALUE_CALLABLE = 15;
const HANDLE_HOST_VALUE_OPAQUE = 16;
const MEDIA_IMAGE = 1;
const MEDIA_AUDIO = 2;
const MEDIA_PDF = 3;
const MEDIA_VIDEO = 4;

function isHostValueHandleType(handleType: number): boolean {
  return handleType === HANDLE_HOST_VALUE_CALLABLE || handleType === HANDLE_HOST_VALUE_OPAQUE;
}

const ordinaryHandleFinalizer = new FinalizationRegistry<bigint>((key) => {
  try {
    releaseWasmHandle(key);
  } catch {
    // Finalizers may run during isolate teardown. Eventual cleanup is best-effort.
  }
});

/** Release one owned wire reference that never reached a host wrapper. */
export function _releaseWireHandle(key: HandleKey): void {
  releaseWasmHandle(keyToBigint(key));
}

export class BamlHandle {
  private readonly rawKey: bigint;
  private readonly finalizerToken: object | undefined;
  private released = false;

  constructor(key: HandleKey, public readonly handleType: number) {
    this.rawKey = keyToBigint(key);
    if (isHostValueHandleType(handleType)) {
      this.finalizerToken = undefined;
    } else {
      this.finalizerToken = {};
      ordinaryHandleFinalizer.register(this, this.rawKey, this.finalizerToken);
    }
  }

  get key(): HandleKey {
    this.assertLive();
    return keyFromBigint(this.rawKey);
  }

  private assertLive(): void {
    if (this.released) throw new Error("BamlHandle has been released");
  }

  _keyForBridge(): bigint {
    this.assertLive();
    return this.rawKey;
  }

  clone(): BamlHandle {
    this.assertLive();
    if (isHostValueHandleType(this.handleType)) return new BamlHandle(this.key, this.handleType);
    return new BamlHandle(keyFromBigint(cloneWasmHandle(this.rawKey)), this.handleType);
  }

  /**
   * The key one more wire occurrence of this handle carries: a fresh engine
   * reference for an engine object. A host value's key goes as it is, taking
   * one more of the host's references to it; refused once the key is no
   * longer registered.
   */
  _cloneKeyForWire(): HandleKey {
    this.assertLive();
    if (isHostValueHandleType(this.handleType)) {
      sendWebHostValueAgain(this.rawKey);
      return keyFromBigint(this.rawKey);
    }
    return keyFromBigint(cloneWasmHandle(this.rawKey));
  }

  _releaseForTest(): boolean {
    if (isHostValueHandleType(this.handleType) || this.released) return false;
    this.released = true;
    if (this.finalizerToken) ordinaryHandleFinalizer.unregister(this.finalizerToken);
    return releaseWasmHandle(this.rawKey);
  }
}

abstract class BamlMedia {
  private readonly finalizerToken = {};
  private released = false;

  protected constructor(private readonly rawKey: bigint, private readonly handleType: number) {
    ordinaryHandleFinalizer.register(this, rawKey, this.finalizerToken);
  }

  protected static cloneKeyFromHandle(handle: BamlHandle, expectedHandleType: number, className: string): bigint {
    if (handle.handleType !== expectedHandleType) {
      throw new TypeError(`${className} requires handle type ${expectedHandleType}, got ${handle.handleType}`);
    }
    return cloneWasmHandle(handle._keyForBridge());
  }

  private assertLive(): void {
    if (this.released) throw new Error(`${this.constructor.name} has been released`);
  }

  _toHandle(): BamlHandle {
    this.assertLive();
    return new BamlHandle(keyFromBigint(cloneWasmHandle(this.rawKey)), this.handleType);
  }

  url(): string | null {
    this.assertLive();
    return mediaWasmUrl(this.rawKey, this.handleType) ?? null;
  }

  /** The base name of the file the content was read from, if any. */
  name(): string | null {
    this.assertLive();
    return mediaWasmName(this.rawKey, this.handleType) ?? null;
  }

  base64(): string {
    this.assertLive();
    return mediaWasmBase64(this.rawKey, this.handleType);
  }

  mimeType(): string | null {
    this.assertLive();
    return mediaWasmMimeType(this.rawKey, this.handleType) ?? null;
  }

  _releaseForTest(): boolean {
    if (this.released) return false;
    this.released = true;
    ordinaryHandleFinalizer.unregister(this.finalizerToken);
    return releaseWasmHandle(this.rawKey);
  }
}

export class BamlImage extends BamlMedia {
  private constructor(rawKey: bigint) { super(rawKey, HANDLE_MEDIA_IMAGE); }
  static fromUrl(url: string, mimeType?: string | null): BamlImage { return new BamlImage(mediaWasmFromUrl(MEDIA_IMAGE, url, mimeType ?? undefined)); }
  static fromFile(file: string, mimeType?: string | null): BamlImage { return new BamlImage(mediaFromFile(MEDIA_IMAGE, file, mimeType)); }
  static fromFileContent(file: string, base64: string, mimeType?: string | null): BamlImage { return new BamlImage(mediaWasmFromFileContent(MEDIA_IMAGE, file, base64, mimeType ?? undefined)); }
  static fromBase64(base64: string, mimeType?: string | null): BamlImage { return new BamlImage(mediaWasmFromBase64(MEDIA_IMAGE, base64, mimeType ?? undefined)); }
  static _fromHandle(handle: BamlHandle): BamlImage { return new BamlImage(this.cloneKeyFromHandle(handle, HANDLE_MEDIA_IMAGE, "BamlImage")); }
}

export class BamlAudio extends BamlMedia {
  private constructor(rawKey: bigint) { super(rawKey, HANDLE_MEDIA_AUDIO); }
  static fromUrl(url: string, mimeType?: string | null): BamlAudio { return new BamlAudio(mediaWasmFromUrl(MEDIA_AUDIO, url, mimeType ?? undefined)); }
  static fromFile(file: string, mimeType?: string | null): BamlAudio { return new BamlAudio(mediaFromFile(MEDIA_AUDIO, file, mimeType)); }
  static fromFileContent(file: string, base64: string, mimeType?: string | null): BamlAudio { return new BamlAudio(mediaWasmFromFileContent(MEDIA_AUDIO, file, base64, mimeType ?? undefined)); }
  static fromBase64(base64: string, mimeType?: string | null): BamlAudio { return new BamlAudio(mediaWasmFromBase64(MEDIA_AUDIO, base64, mimeType ?? undefined)); }
  static _fromHandle(handle: BamlHandle): BamlAudio { return new BamlAudio(this.cloneKeyFromHandle(handle, HANDLE_MEDIA_AUDIO, "BamlAudio")); }
}

export class BamlVideo extends BamlMedia {
  private constructor(rawKey: bigint) { super(rawKey, HANDLE_MEDIA_VIDEO); }
  static fromUrl(url: string, mimeType?: string | null): BamlVideo { return new BamlVideo(mediaWasmFromUrl(MEDIA_VIDEO, url, mimeType ?? undefined)); }
  static fromFile(file: string, mimeType?: string | null): BamlVideo { return new BamlVideo(mediaFromFile(MEDIA_VIDEO, file, mimeType)); }
  static fromFileContent(file: string, base64: string, mimeType?: string | null): BamlVideo { return new BamlVideo(mediaWasmFromFileContent(MEDIA_VIDEO, file, base64, mimeType ?? undefined)); }
  static fromBase64(base64: string, mimeType?: string | null): BamlVideo { return new BamlVideo(mediaWasmFromBase64(MEDIA_VIDEO, base64, mimeType ?? undefined)); }
  static _fromHandle(handle: BamlHandle): BamlVideo { return new BamlVideo(this.cloneKeyFromHandle(handle, HANDLE_MEDIA_VIDEO, "BamlVideo")); }
}

export class BamlPdf extends BamlMedia {
  private constructor(rawKey: bigint) { super(rawKey, HANDLE_MEDIA_PDF); }
  static fromUrl(url: string, mimeType?: string | null): BamlPdf { return new BamlPdf(mediaWasmFromUrl(MEDIA_PDF, url, mimeType ?? undefined)); }
  static fromFile(file: string, mimeType?: string | null): BamlPdf { return new BamlPdf(mediaFromFile(MEDIA_PDF, file, mimeType)); }
  static fromFileContent(file: string, base64: string, mimeType?: string | null): BamlPdf { return new BamlPdf(mediaWasmFromFileContent(MEDIA_PDF, file, base64, mimeType ?? undefined)); }
  static fromBase64(base64: string, mimeType?: string | null): BamlPdf { return new BamlPdf(mediaWasmFromBase64(MEDIA_PDF, base64, mimeType ?? undefined)); }
  static _fromHandle(handle: BamlHandle): BamlPdf { return new BamlPdf(this.cloneKeyFromHandle(handle, HANDLE_MEDIA_PDF, "BamlPdf")); }
}

const MAX_UINT64 = (1n << 64n) - 1n;
const DECIMAL_UINT64 = /^\+?[0-9]+$/;
let callCancellationObserver: ((callId: bigint) => void) | undefined;

function parseCallId(callId: string): bigint {
  if (typeof callId !== "string" || !DECIMAL_UINT64.test(callId)) {
    throw new TypeError("callId must be a decimal uint64 string");
  }
  const parsed = BigInt(callId);
  if (parsed > MAX_UINT64) throw new TypeError("callId must be a decimal uint64 string");
  return parsed;
}

function cancelCallId(callId: bigint): boolean {
  callCancellationObserver?.(callId);
  return cancelWasmFunctionCall(callId);
}

export function _setCallCancellationObserverForTest(observer: ((callId: bigint) => void) | undefined): void {
  callCancellationObserver = observer;
}

export class BamlRuntime {
  static initializeRuntimeFromBlob(bytecode: string | Uint8Array, embeddedBamlToml?: string): BamlRuntime {
    ensureWebSysopsConfigured();
    try {
      stageRuntimeBytecode(bytecode, embeddedBamlToml);
    } catch (error) {
      throw wrapNativeError(error);
    }
    runtime = new BamlRuntime();
    return runtime;
  }
  static initializeRuntime(rootPath: string, files: Record<string, string>): BamlRuntime {
    ensureWebSysopsConfigured();
    try {
      stageRuntimeSources(rootPath, files);
    } catch (error) {
      throw wrapNativeError(error);
    }
    runtime = new BamlRuntime();
    return runtime;
  }
  /**
   * `encodedArgs` is the call's control part; `kwargs` (by declared parameter
   * name) and the `$baml.cancel` token are JavaScript values the bridge
   * encodes against the target's declared types before the call goes out.
   */
  callFunctionSync(encodedArgs: Uint8Array, kwargs: Record<string, unknown> | null = null, cancel: unknown = null): Uint8Array {
    try {
      return callWasmFunctionSync(encodedArgs, kwargs, cancel);
    } catch (error) {
      throw wrapNativeError(error);
    }
  }
  async callFunction(encodedArgs: Uint8Array, kwargs: Record<string, unknown> | null = null, cancel: unknown = null): Promise<Uint8Array> {
    try {
      return await callWasmFunction(encodedArgs, kwargs, cancel);
    } catch (error) {
      throw wrapNativeError(error);
    }
  }
}

/** Install the declared types a generated SDK's typemap carries, or clear them with `null`. */
export function registerProgramDescriptor(descriptor: string | null): void {
  try {
    registerWasmProgramDescriptor(descriptor ?? undefined);
  } catch (error) {
    throw wrapNativeError(error);
  }
}

/** Install the runtime's answers to the bridge's walker (see `hostAdapter`). */
export function registerHostAdapter(adapter: object): void {
  registerWasmHostAdapter(adapter);
}

let runtime: BamlRuntime | undefined;
let hostRelease: ((key: HandleKey) => void) | undefined;

export function getRuntime(): BamlRuntime {
  if (!runtime) throw new BamlClientError("BAML runtime has not been initialized");
  return runtime;
}
/**
 * Finalize the SDK lifetime: drain in-flight calls and spawned work, then
 * release the runtime. Repeated calls are harmless; BAML calls made
 * afterwards fail.
 */
export async function shutdownRuntime(): Promise<void> {
  try {
    await shutdownWasmRuntime();
  } catch (error) {
    throw wrapNativeError(error);
  }
  runtime = undefined;
}
export function newFunctionCall(): bigint { return newWasmFunctionCall(); }
export function releaseFunctionCall(callId: string): boolean { return releaseWasmFunctionCall(parseCallId(callId)); }
export function invocationClockNs(callId: string): string { return invocationWasmClockNs(parseCallId(callId)).toString(); }
export interface WebHostExecution { state: BamlHandle; cancel: Uint8Array; cancelled: boolean; }
const hostExecutions = new Map<number, WebHostExecution>();
registerWebHostCancelCallback((id: number) => { const execution = hostExecutions.get(id); if (execution) execution.cancelled = true; });
export function _hostInvocationFrame(execution: object): [BamlHandle, Uint8Array] {
    const frame = execution as WebHostExecution;
    return [frame.state.clone(), wasmCloneOutboundValue(frame.cancel)];
}
export function _traceSelection(handle: BamlHandle, callId: string): [Uint8Array, BamlHandle | undefined] {
    const [wire, owner] = wasmTraceSelection(parseCallId(callId), keyToBigint(handle.key)) as [Uint8Array, bigint | null];
    return [wire, owner == null ? undefined : new BamlHandle(keyFromBigint(owner), 20)];
}
export function _invocationContext(handle?: BamlHandle): Uint8Array { return wasmInvocationContext(handle ? keyToBigint(handle.key) : 0n); }
export function _watchInvocationCancellation(handle: BamlHandle, callback: () => void): object { return wasmWatchInvocationCancellation(keyToBigint(handle.key), callback); }
export function _isInvocationCancelled(handle: BamlHandle): boolean { return wasmIsInvocationCancelled(keyToBigint(handle.key)); }
export function _startHostCallExecution(execution: object): string | null { return (execution as WebHostExecution).cancelled ? null : ""; }
export function _finishHostCallExecution(_execution: object): void { }
function releaseControlValue(value: baml_bridge.cffi.v1.IBamlOutboundValue): void {
    if (value.handleValue) {
        // A host value's key is the host's own; the engine's pin on it is a row to release.
        const owned = isHostValueHandleType(value.handleValue.handleType ?? 0) ? value.handleValue.pin : value.handleValue.key;
        const key = owned == null ? 0n : BigInt(owned.toString());
        if (key !== 0n) releaseWasmHandle(key);
    }
    for (const item of value.listValue?.items ?? []) releaseControlValue(item);
    for (const item of value.tupleValue?.items ?? []) releaseControlValue(item);
    for (const item of value.mapValue?.entries ?? value.classValue?.fields ?? []) if (item.value) releaseControlValue(item.value);
    if (value.unionVariantValue?.value) releaseControlValue(value.unionVariantValue.value);
}
export function _discardHostCallArgs(bytes: Uint8Array): void {
  const call = baml_bridge.cffi.v1.BamlToHostCall.decode(bytes);
  for (const arg of call.args) if (arg.value) releaseControlValue(arg.value);
}
export function cancelFunctionCall(callId: bigint | string): boolean {
  const parsed = typeof callId === "bigint" ? callId : parseCallId(callId);
  if (parsed < 0n || parsed > MAX_UINT64) {
    throw new TypeError("callId must be a decimal uint64 string");
  }
  return cancelCallId(parsed);
}
export function getVersion(): string { return getWasmVersion(); }
export function getToolchainVersion(): string { return getWasmToolchainVersion(); }
export function getBridgeRuntimeVersion(): string { return getWasmBridgeRuntimeVersion(); }
export function mintHostValueKey(): HandleKey { return keyFromBigint(mintWebHostValueKey()); }
/** Give back one reference to a host value whose send never reached the engine. */
export function releaseHostValueKey(key: HandleKey): void { releaseWebHostValue(keyToBigint(key)); }
/** Test-only: how many host-value keys (callable and opaque) are registered. */
export function _hostValueCount(): number { return _testWebHostValueCount(); }
/** Test-only: whether `key` is registered. */
export function _hostValueRegistered(key: HandleKey): boolean { return _testWebHostValueRegistered(keyToBigint(key)); }
export function registerHostValueReleaseCallback(callback: (key: HandleKey) => void): void {
  hostRelease = callback;
  registerWebHostValueReleaseCallback((key: bigint) => hostRelease?.(keyFromBigint(key)));
}
/** A host function's instrumentation marker: the Web has no host instrumentation, so none exists. */
export type _HostMarker = never;
export function registerHostCallable(callback: (callId: number, args: Uint8Array, execution?: object) => void, marker?: object): HandleKey {
    if (marker) throw new TypeError("host instrumentation is not supported in Web");
    return keyFromBigint(registerWebHostCallable((bytes: Uint8Array) => {
        const wire = baml_bridge.cffi.v1.HostInvocation.decode(bytes);
        const execution = { state: new BamlHandle(keyFromBigint(BigInt(wire.effectiveState.toString())), 19), cancel: baml_bridge.cffi.v1.BamlOutboundValue.encode(wire.cancel!).finish(), cancelled: false };
        hostExecutions.set(wire.callbackId, execution);
        // Controls stay owned until completeHostCall reports actual exit.
        hostControls.set(wire.callbackId, wire.cancel ?? undefined);
        callback(wire.callbackId, wire.applicationArgs, execution);
    }));
}
const hostControls = new Map<number, baml_bridge.cffi.v1.IBamlOutboundValue | undefined>();
function finishHostCall(callId: number): void {
    const controls = hostControls.get(callId);
    hostControls.delete(callId);
    if (controls) releaseControlValue(controls);
    hostExecutions.delete(callId);
}
/** Complete a host call as the host's own exception; the engine builds the `baml.errors.HostCallable`. */
export function completeHostCallRaised(callId: number, className: string, message: string, stack: string | undefined, handle: HandleKey): void {
  try { completeWebHostCallRaised(callId, className, message, stack, keyToBigint(handle).toString()); }
  finally { finishHostCall(callId); }
}
/** Complete a host call as a failure of the bridge's own (`baml.panics.SdkPanic`). */
export function completeHostCallBridgeFailure(callId: number, message: string): void {
  try { completeWebHostCallBridgeFailure(callId, message); }
  finally { finishHostCall(callId); }
}
/**
 * Complete a host call with its result, encoded by the bridge against the
 * return type the callable was bound to. A result that does not fit completes
 * the call as a `HostContractViolation` panic; an error raised while the value
 * was read throws and leaves the call open for the caller to complete as an
 * error. Returns the outcome the engine sees, `'ok'` or `'error'`.
 */
export function completeHostCallValue(callId: number, value: unknown): string {
    let completed = false;
    try { const outcome = completeWebHostCallValue(callId, value); completed = true; return outcome; }
    catch (error) { throw wrapNativeError(error); }
    finally { if (completed) finishHostCall(callId); }
}
/**
 * Complete a host call with a thrown BAML value, encoded by the bridge against
 * the callable's declared throws type; a panic value (`isPanic`) against
 * `unknown`, since a panic is a panic whatever the callable declares.
 */
export function completeHostCallThrow(callId: number, value: unknown, isPanic: boolean): void {
    let completed = false;
    try { completeWebHostCallThrow(callId, value, isPanic); completed = true; }
    catch (error) { throw wrapNativeError(error); }
    finally { if (completed) finishHostCall(callId); }
}
export function _seedMediaHandle(): [HandleKey, number] {
  return [keyFromBigint(seedWasmMediaHandle()), HANDLE_MEDIA_IMAGE];
}
