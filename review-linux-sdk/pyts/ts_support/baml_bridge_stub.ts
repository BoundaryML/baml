// Test-only stand-in for `@boundaryml/baml-bridge`: the fixture tests import
// its error classes and media types; on the native back end they come from
// the generated runtime. Bridge-only surfaces throw NativeUnavailableError.
import { NativeUnavailableError } from "./baml_sdk/_baml_rt.js";
export { BamlAbortError, BamlError, BamlPanic, BamlCancelledError, BamlTimeoutError } from "./baml_sdk/_baml_native.js";
export { BamlImage, BamlAudio, BamlPdf, BamlVideo } from "./baml_sdk/_baml_native.js";
const bridgeOnly = (name: string) => (..._args: unknown[]): never => {
  throw new NativeUnavailableError(`${name} is not available on the native back end (a surface of today's bridge only)`);
};
export const _currentExecutionContext = bridgeOnly("_currentExecutionContext");
export const _withExecutionContext = bridgeOnly("_withExecutionContext");
export const initializeRuntimeFromBlob = bridgeOnly("initializeRuntimeFromBlob");
export const getRuntime = bridgeOnly("getRuntime");
export const callFunction = bridgeOnly("callFunction");
export const callFunctionSync = bridgeOnly("callFunctionSync");
