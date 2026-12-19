import CBamlBridge
import Foundation

private let bamlGlobalCompletion: BamlResultCallback = { callbackId, content, length in
    let data: Data
    if let content, length > 0 {
        data = Data(bytes: content, count: Int(length))
    } else {
        data = Data()
    }
    BamlRuntime.shared.completePending(callbackId: callbackId, payload: data)
}

func reportUnhandledSpawnError(
    payload: Data,
    cancelled: Bool,
    hostDefault: (any Error) -> Void = { error in
        fatalError("Unhandled BAML spawn error: \(error)")
    }
) {
    do {
        _ = try unwrapEnvelope(payload)
        throw BamlDecodeError.unsupported("spawned work failed without an error result")
    } catch {
        if cancelled {
            FileHandle.standardError.write(Data("BAML spawned work was cancelled: \(error)\n".utf8))
        } else {
            hostDefault(error)
        }
    }
}

private let bamlGlobalUnhandledSpawnError: BamlUnhandledSpawnErrorCallback = {
    content, length, cancelled in
    let data: Data
    if let content, length > 0 {
        data = Data(bytes: content, count: Int(length))
    } else {
        data = Data()
    }
    reportUnhandledSpawnError(payload: data, cancelled: cancelled != 0)
}

private func bamlShutdownAtExit() {
    BamlRuntime.shared.shutdown()
}

public final class BamlRuntime: @unchecked Sendable {
    public static let shared = BamlRuntime()

    private let lock = NSLock()
    private var pending: [UInt32: @Sendable (Result<Data, Error>) -> Void] = [:]
    private var nextCallbackId: UInt32 = 1
    private var initialized = false
    private var shutdownHookRegistered = false

    private init() {}

    public static func nativeVersion() -> String {
        String(decoding: BamlApi.takeBuffer(BamlApi.version()), as: UTF8.self)
    }

    public static func toolchainVersion() -> String {
        BamlBridgeIdentity.toolchainVersion
    }

    public static func bridgeRuntimeVersion() -> String {
        BamlBridgeIdentity.bridgeRuntimeVersion
    }

    public func initialize(
        bytecode: Data,
        sdkVersion: String? = nil,
        embeddedBamlToml: String? = nil
    ) {
        lock.lock()
        defer { lock.unlock() }
        guard !initialized else { return }

        _ = sdkVersion
        let versionBytes = Array(BamlBridgeIdentity.toolchainVersion.utf8)
        let nameBytes = Array(BamlBridgeIdentity.runtimeName.utf8)
        let runtimeVersionBytes = Array(BamlBridgeIdentity.bridgeRuntimeVersion.utf8)
        let registerError = versionBytes.withUnsafeBufferPointer { versionBuffer -> BamlBuffer in
            nameBytes.withUnsafeBufferPointer { nameBuffer in
                runtimeVersionBytes.withUnsafeBufferPointer { runtimeVersionBuffer in
                var info = BamlBridgeInfoV1(
                    struct_size: MemoryLayout<BamlBridgeInfoV1>.size,
                    language: BAML_BRIDGE_LANGUAGE_SWIFT.rawValue,
                    sdk_version: versionBuffer.baseAddress,
                    sdk_version_len: versionBuffer.count,
                    bridge_runtime_name: nameBuffer.baseAddress,
                    bridge_runtime_name_len: nameBuffer.count,
                    bridge_runtime_version: runtimeVersionBuffer.baseAddress,
                    bridge_runtime_version_len: runtimeVersionBuffer.count
                )
                return BamlApi.registerBridge(&info)
            }
            }
        }
        let message = String(decoding: BamlApi.takeBuffer(registerError), as: UTF8.self)
        if !message.isEmpty {
            fatalError(message)
        }

        BamlApi.registerUnhandledSpawnErrorCallback(bamlGlobalUnhandledSpawnError)

        let errorBuffer = bytecode.withUnsafeBytes { buf -> BamlBuffer in
            if let embeddedBamlToml {
                return embeddedBamlToml.withCString { manifest in
                    BamlApi.initializeRuntimeFromBlobWithMetadata(
                        buf.baseAddress?.assumingMemoryBound(to: UInt8.self),
                        buf.count,
                        manifest
                    )
                }
            }
            return BamlApi.initializeRuntimeFromBlob(
                buf.baseAddress?.assumingMemoryBound(to: UInt8.self), buf.count)
        }
        let initError = String(decoding: BamlApi.takeBuffer(errorBuffer), as: UTF8.self)
        if !initError.isEmpty {
            fatalError(initError)
        }

        BamlApi.registerCallback(bamlGlobalCompletion)
        BamlApi.registerHostDispatchV2(bamlHostDispatch)
        BamlApi.registerHostCancelCallback(bamlHostCancel)
        BamlApi.registerHostReleaseCallback(bamlHostRelease)
        if !shutdownHookRegistered {
            guard atexit(bamlShutdownAtExit) == 0 else {
                fatalError("BAML runtime shutdown hook registration failed")
            }
            shutdownHookRegistered = true
        }
        initialized = true
    }

    public func shutdown() {
        let message = String(decoding: BamlApi.takeBuffer(BamlApi.shutdownRuntime()), as: UTF8.self)
        if !message.isEmpty {
            fatalError("BAML runtime shutdown failed: \(message)")
        }
        lock.lock()
        initialized = false
        lock.unlock()
    }

    public func callSync<R>(
        _ fqn: String,
        args: [BamlArgument],
        typeArgs: [BamlTypeArgument] = [],
        baml: BamlInvocationOptions = .init(),
        returns slot: BamlSlot<R>
    ) throws -> R {
        try slot._bamlDecode(callRawSync(fqn, args: args, typeArgs: typeArgs, baml: baml))
    }

    public func call<R>(
        _ fqn: String,
        args: [BamlArgument],
        typeArgs: [BamlTypeArgument] = [],
        baml: BamlInvocationOptions = .init(),
        returns slot: BamlSlot<R>
    ) async throws -> R {
        try slot._bamlDecode(await callRaw(fqn, args: args, typeArgs: typeArgs, baml: baml))
    }

    public func callSync<R: BamlDecodable>(
        _ fqn: String,
        args: [BamlArgument],
        typeArgs: [BamlTypeArgument] = [],
        baml: BamlInvocationOptions = .init()
    ) throws -> R {
        try R._bamlDecode(unwrapEnvelope(invokeSync(fqn, args: args, typeArgs: typeArgs, baml: baml)))
    }

    public func callRawSync(
        _ fqn: String,
        args: [BamlArgument],
        typeArgs: [BamlTypeArgument] = [],
        baml: BamlInvocationOptions = .init()
    ) throws -> BamlOutboundValue {
        try unwrapEnvelope(invokeSync(fqn, args: args, typeArgs: typeArgs, baml: baml))
    }

    public func callRaw(
        _ fqn: String,
        args: [BamlArgument],
        typeArgs: [BamlTypeArgument] = [],
        baml: BamlInvocationOptions = .init()
    ) async throws -> BamlOutboundValue {
        do {
            return try unwrapEnvelope(await invokeAsync(fqn, args: args, typeArgs: typeArgs, baml: baml))
        } catch let panic as BamlPanic where panic.className == "baml.panics.Cancelled" {
            throw CancellationError()
        }
    }

    public func callHandleRaw(
        _ handleKey: UInt64,
        args: [BamlArgument],
        baml: BamlInvocationOptions = .init()
    ) async throws -> BamlOutboundValue {
        do {
            return try unwrapEnvelope(await invokeHandleAsync(handleKey, args: args, baml: baml))
        } catch let panic as BamlPanic where panic.className == "baml.panics.Cancelled" {
            throw CancellationError()
        }
    }

    public func callHandleRawSync(_ handleKey: UInt64, args: [BamlArgument], baml: BamlInvocationOptions = .init()) throws -> BamlOutboundValue {
        let callId = BamlApi.newFunctionCall()
        let payload = try encodeCallArgs(args, callId: callId, callTarget: .functionHandle(handleKey), baml: baml)
        let box = ResultBox(); let semaphore = DispatchSemaphore(value: 0)
        let callback = registerPending { result in box.store(result); semaphore.signal() }
        dispatch(payload: payload, callbackId: callback); semaphore.wait()
        return try unwrapEnvelope(box.take().get())
    }

    public func callSyncVoid(
        _ fqn: String,
        args: [BamlArgument],
        typeArgs: [BamlTypeArgument] = [],
        baml: BamlInvocationOptions = .init()
    ) throws {
        _ = try unwrapEnvelope(invokeSync(fqn, args: args, typeArgs: typeArgs, baml: baml))
    }

    public func call<R: BamlDecodable>(
        _ fqn: String,
        args: [BamlArgument],
        typeArgs: [BamlTypeArgument] = [],
        baml: BamlInvocationOptions = .init()
    ) async throws -> R {
        do {
            return try R._bamlDecode(unwrapEnvelope(await invokeAsync(fqn, args: args, typeArgs: typeArgs, baml: baml)))
        } catch let panic as BamlPanic where panic.className == "baml.panics.Cancelled" {
            throw CancellationError()
        }
    }

    public func callVoid(
        _ fqn: String,
        args: [BamlArgument],
        typeArgs: [BamlTypeArgument] = [],
        baml: BamlInvocationOptions = .init()
    ) async throws {
        do {
            _ = try unwrapEnvelope(await invokeAsync(fqn, args: args, typeArgs: typeArgs, baml: baml))
        } catch let panic as BamlPanic where panic.className == "baml.panics.Cancelled" {
            throw CancellationError()
        }
    }

    private func invokeSync(
        _ fqn: String,
        args: [BamlArgument],
        typeArgs: [BamlTypeArgument] = [],
        baml: BamlInvocationOptions = .init()
    ) throws -> Data {
        assertNotBlockingMainThreadInDebug(fqn)
        let protoCallId = BamlApi.newFunctionCall()
        let payload = try encodeCallArgs(
            args,
            typeArgs: typeArgs,
            callId: protoCallId,
            callTarget: .functionName(fqn), baml: baml
        )

        let box = ResultBox()
        let semaphore = DispatchSemaphore(value: 0)
        let callbackId = registerPending { result in
            box.store(result)
            semaphore.signal()
        }
        dispatch(payload: payload, callbackId: callbackId)
        semaphore.wait()
        return try box.take().get()
    }

    private func invokeAsync(
        _ fqn: String,
        args: [BamlArgument],
        typeArgs: [BamlTypeArgument] = [],
        baml: BamlInvocationOptions = .init()
    ) async throws -> Data {
        let protoCallId = BamlApi.newFunctionCall()
        let payload = try encodeCallArgs(
            args,
            typeArgs: typeArgs,
            callId: protoCallId,
            callTarget: .functionName(fqn), baml: baml
        )

        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                let callbackId = registerPending { result in
                    continuation.resume(with: result)
                }
                dispatch(payload: payload, callbackId: callbackId)
            }
        } onCancel: {
            _ = BamlApi.cancelFunctionCall(protoCallId)
        }
    }

    private func invokeHandleAsync(
        _ handleKey: UInt64,
        args: [BamlArgument],
        baml: BamlInvocationOptions = .init()
    ) async throws -> Data {
        precondition(handleKey != 0, "cannot invoke a zero BAML function handle")
        let protoCallId = BamlApi.newFunctionCall()
        let payload = try encodeCallArgs(
            args,
            callId: protoCallId,
            callTarget: .functionHandle(handleKey), baml: baml
        )

        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                let callbackId = registerPending { result in
                    continuation.resume(with: result)
                }
                dispatch(payload: payload, callbackId: callbackId)
            }
        } onCancel: {
            _ = BamlApi.cancelFunctionCall(protoCallId)
        }
    }

    private func registerPending(
        _ completion: @escaping @Sendable (Result<Data, Error>) -> Void
    ) -> UInt32 {
        lock.lock()
        defer { lock.unlock() }
        let id = nextCallbackId
        nextCallbackId = nextCallbackId &+ 1
        if nextCallbackId == 0 { nextCallbackId = 1 }
        pending[id] = completion
        return id
    }

    fileprivate func completePending(callbackId: UInt32, payload: Data) {
        lock.lock()
        let completion = pending.removeValue(forKey: callbackId)
        lock.unlock()
        completion?(.success(payload))
    }

    private func dispatch(payload: Data, callbackId: UInt32) {
        BamlNativeThread.shared.run {
            payload.withUnsafeBytes { buf in
                BamlApi.callFunction(
                    buf.baseAddress?.assumingMemoryBound(to: UInt8.self),
                    buf.count,
                    callbackId
                )
            }
        }
    }

    private func assertNotBlockingMainThreadInDebug(_ fqn: String) {
        #if DEBUG
        if Thread.isMainThread, ProcessInfo.processInfo.environment["BAML_BRIDGE_SWIFT_ALLOW_MAIN_THREAD_SYNC"] == nil {
            print("warning: sync BAML call `\(fqn)` on the main thread — prefer the async form (set BAML_BRIDGE_SWIFT_ALLOW_MAIN_THREAD_SYNC=1 to silence)")
        }
        #endif
    }
}

private final class ResultBox: @unchecked Sendable {
    private var value: Result<Data, Error>?
    private let lock = NSLock()

    func store(_ result: Result<Data, Error>) {
        lock.lock()
        defer { lock.unlock() }
        value = result
    }

    func take() -> Result<Data, Error> {
        lock.lock()
        defer { lock.unlock() }
        guard let value else {
            return .failure(BamlDecodeError.unsupported("completion signaled without a result"))
        }
        return value
    }
}

final class BamlNativeThread: @unchecked Sendable {
    static let shared = BamlNativeThread()

    private static let stackSize = 8 << 20

    private let condition = NSCondition()
    private var queue: [@Sendable () -> Void] = []

    private init() {
        let thread = Thread { [unowned self] in self.serve() }
        thread.name = "baml-native"
        thread.stackSize = Self.stackSize
        thread.start()
    }

    func run(_ body: @escaping @Sendable () -> Void) {
        condition.lock()
        queue.append(body)
        condition.signal()
        condition.unlock()
    }

    private func serve() {
        while true {
            condition.lock()
            while queue.isEmpty {
                condition.wait()
            }
            let pending = queue
            queue.removeAll(keepingCapacity: true)
            condition.unlock()
            for body in pending {
                body()
            }
        }
    }
}
