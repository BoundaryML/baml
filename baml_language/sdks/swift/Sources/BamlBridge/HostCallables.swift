import CBamlBridge
import Foundation

struct BamlHostFault: Error {
    let message: String
}

public struct BamlHostArgs: Sendable {
    let positional: [BamlOutboundValue]
    let named: [String: BamlOutboundValue]

    init(_ call: BamlBridge_Cffi_V1_BamlToHostCall, signature: BamlTypeDescriptor) throws(BamlHostFault) {
        guard case .function(let function)? = signature.raw.ty else {
            throw BamlHostFault(message: "the host callable is not stated as a function type")
        }
        let required = function.params.filter { $0.mode != .optional }.count
        let optional = Set(function.params.filter { $0.mode == .optional }.map(\.name))
        var positional: [BamlOutboundValue] = []
        var named: [String: BamlOutboundValue] = [:]
        for arg in call.args {
            if arg.isOptionalArg {
                guard optional.contains(arg.argName) else {
                    throw BamlHostFault(message: "the callback was passed `\(arg.argName)`, which is not one of its optional parameters")
                }
                guard named.updateValue(BamlOutboundValue(arg.value), forKey: arg.argName) == nil else {
                    throw BamlHostFault(message: "the callback was passed `\(arg.argName)` twice")
                }
            } else {
                positional.append(BamlOutboundValue(arg.value))
            }
        }
        guard positional.count == required else {
            throw BamlHostFault(
                message: "the callback takes \(required) positional argument(s) but was passed \(positional.count)"
            )
        }
        self.positional = positional
        self.named = named
    }

    public func required<T>(_ index: Int, as slot: BamlSlot<T>) throws -> T {
        guard positional.indices.contains(index) else {
            throw BamlHostFault(message: "the callback has no positional argument \(index)")
        }
        do {
            return try slot._bamlDecode(positional[index])
        } catch {
            throw BamlHostFault(message: "positional argument \(index) could not be decoded: \(error)")
        }
    }

    public func optional<T: Sendable>(_ name: String, as slot: BamlSlot<T>) throws -> BamlOptional<T> {
        guard let value = named[name] else { return .unset }
        switch value.normalized.value {
        case nil, .nullValue: return .null
        default:
            do {
                return .value(try slot._bamlDecode(value))
            } catch {
                throw BamlHostFault(message: "argument `\(name)` could not be decoded: \(error)")
            }
        }
    }

    public func result<Value>(_ value: Value, as slot: BamlSlot<Value>) throws -> BamlInboundValue {
        do {
            return try slot._bamlEncode(value)
        } catch {
            throw BamlHostFault(message: "the callback's result could not be encoded: \(error)")
        }
    }
}

public struct BamlThrownValue: Error {
    public let value: any Sendable

    public init<Value: Sendable>(_ value: Value) {
        self.value = value
    }
}

public struct BamlThrownSlot: Sendable {
    private let slot: any ThrownSlot

    public init<Value>(_ slot: BamlSlot<Value>) {
        self.slot = TypedThrownSlot(slot: slot)
    }

    func encode(_ value: any Sendable) throws -> BamlInboundValue? {
        try slot.encode(value)
    }
}

private protocol ThrownSlot: Sendable {
    func encode(_ value: any Sendable) throws -> BamlInboundValue?
}

private struct TypedThrownSlot<Value>: ThrownSlot {
    let slot: BamlSlot<Value>

    func encode(_ value: any Sendable) throws -> BamlInboundValue? {
        guard let value = value as? Value else { return nil }
        return try slot._bamlEncode(value)
    }
}

public struct BamlHostCallable: Sendable {
    let functionType: BamlTypeDescriptor
    let thrown: [BamlThrownSlot]
    let body: @Sendable (BamlHostArgs) async throws -> BamlInboundValue

    public init(
        functionType: BamlTypeDescriptor,
        thrown: [BamlThrownSlot],
        _ body: @escaping @Sendable (BamlHostArgs) async throws -> BamlInboundValue
    ) {
        self.functionType = functionType
        self.thrown = thrown
        self.body = body
    }

    func _bamlEncode() -> BamlInboundValue {
        let key = HostCallableRegistry.shared.register(.callable(self))
        var handle = BamlBridge_Cffi_V1_BamlHandle()
        handle.key = key
        handle.handleType = .hostValueCallable
        var v = BamlBridge_Cffi_V1_InboundValue()
        v.valueType = functionType.raw
        v.handle = handle
        return BamlInboundValue(v)
    }

    func invoke(_ argsData: Data) async -> BamlBridge_Cffi_V1_HostCallCompletion.OneOf_Outcome {
        let outcome = await run(argsData)
        switch outcome {
        case .returned(let value), .thrown(let value):
            guard let refusal = BamlWireDepth.refusal(of: value, below: BamlWireDepth.resultDepth) else {
                return outcome
            }
            releaseInbound(value)
            return .bridgeFailure("the callback's value cannot cross: \(refusal)")
        case .raised, .contractViolation, .bridgeFailure:
            return outcome
        }
    }

    private func run(_ argsData: Data) async -> BamlBridge_Cffi_V1_HostCallCompletion.OneOf_Outcome {
        let call: BamlBridge_Cffi_V1_BamlToHostCall
        do {
            call = try BamlBridge_Cffi_V1_BamlToHostCall(serializedBytes: argsData)
        } catch {
            return .bridgeFailure("the callback's arguments could not be read: \(error)")
        }
        for arg in call.args { releaseUnownedRows(arg.value) }
        guard !Task.isCancelled else {
            return .bridgeFailure("the callback was cancelled before it ran")
        }
        let args: BamlHostArgs
        do throws(BamlHostFault) {
            args = try BamlHostArgs(call, signature: functionType)
        } catch {
            return .bridgeFailure(error.message)
        }
        do {
            return .returned(try await body(args).raw)
        } catch let fault as BamlHostFault {
            return .bridgeFailure(fault.message)
        } catch let thrown as BamlThrownValue {
            return thrownOutcome(thrown.value)
        } catch let error as BamlError {
            return forwardedOutcome(error.payload, error)
        } catch let panic as BamlPanic {
            return forwardedOutcome(panic.payload, panic)
        } catch is CancellationError {
            return .thrown(cancelledPanic())
        } catch {
            return .raised(HostCallableRegistry.shared.hostException(error))
        }
    }

    private func thrownOutcome(
        _ value: any Sendable
    ) -> BamlBridge_Cffi_V1_HostCallCompletion.OneOf_Outcome {
        do {
            for slot in thrown {
                if let encoded = try slot.encode(value) {
                    return .thrown(encoded.raw)
                }
            }
            guard let typed = value as? any BamlTyped else {
                return .bridgeFailure(
                    "the callback's thrown \(type(of: value)) fills no declared throws type "
                        + "and has no BAML type of its own"
                )
            }
            return .thrown(try typed._bamlEncode().raw)
        } catch {
            return .bridgeFailure("the callback's thrown value could not be encoded: \(error)")
        }
    }

    private func forwardedOutcome(
        _ payload: BamlOutboundValue?,
        _ error: any Error
    ) -> BamlBridge_Cffi_V1_HostCallCompletion.OneOf_Outcome {
        guard let payload else {
            return .raised(HostCallableRegistry.shared.hostException(error))
        }
        do throws(BamlHostFault) {
            return .thrown(try restate(payload.raw))
        } catch {
            return .bridgeFailure("the forwarded BAML error could not be sent back: \(error.message)")
        }
    }
}

private func cancelledPanic() -> BamlBridge_Cffi_V1_InboundValue {
    var message = BamlBridge_Cffi_V1_InboundMapEntry()
    message.stringKey = "message"
    message.value.stringValue = "the Swift host callable was cancelled"
    var cls = BamlBridge_Cffi_V1_InboundClassValue()
    cls.fields = [message]
    var value = BamlBridge_Cffi_V1_InboundValue()
    value.valueType = BamlTypeDescriptor.classType("baml.panics.Cancelled").raw
    value.classValue = cls
    return value
}

final class HostCallableRegistry: @unchecked Sendable {
    static let shared = HostCallableRegistry()

    enum Entry {
        case callable(BamlHostCallable)
        case opaqueError(any Error)
    }

    private struct Registration {
        let entry: Entry
        var count: UInt64
    }

    private let lock = NSLock()
    private var registrations: [UInt64: Registration] = [:]
    private var nextKey: UInt64 = 1

    func register(_ entry: Entry) -> UInt64 {
        lock.lock()
        defer { lock.unlock() }
        let key = nextKey
        nextKey &+= 1
        registrations[key] = Registration(entry: entry, count: 1)
        return key
    }

    func sendAgain(_ key: UInt64) throws(BamlHostKeyGone) {
        lock.lock()
        defer { lock.unlock() }
        guard registrations[key] != nil else { throw BamlHostKeyGone(key: key) }
        registrations[key]!.count += 1
    }

    func release(_ key: UInt64, count: UInt64) {
        lock.lock()
        defer { lock.unlock() }
        guard let registration = registrations[key] else { return }
        assert(count > 0 && count <= registration.count, "released \(count) of \(registration.count) references to host key \(key)")
        if count >= registration.count {
            registrations.removeValue(forKey: key)
        } else {
            registrations[key]!.count -= count
        }
    }

    func lookup(_ key: UInt64) -> Entry? {
        lock.lock()
        defer { lock.unlock() }
        return registrations[key]?.entry
    }

    func references(to key: UInt64) -> UInt64 {
        lock.lock()
        defer { lock.unlock() }
        return registrations[key]?.count ?? 0
    }

    var registeredKeys: Set<UInt64> {
        lock.lock()
        defer { lock.unlock() }
        return Set(registrations.keys)
    }

    func dispatch(key: UInt64, callId: UInt32, argsData: Data) async {
        guard case .callable(let callable) = lookup(key) else {
            completeHostCall(
                callId: callId,
                outcome: .bridgeFailure("no Swift host callable is registered for the dispatched key")
            )
            return
        }
        completeHostCall(callId: callId, outcome: await callable.invoke(argsData))
    }

    func hostException(_ error: any Error) -> BamlBridge_Cffi_V1_HostException {
        var exception = BamlBridge_Cffi_V1_HostException()
        exception.message = String(describing: error)
        exception.className = String(describing: type(of: error))
        exception.language = "swift"
        exception.handle = register(.opaqueError(error))
        return exception
    }
}

struct BamlHostKeyGone: Error, CustomStringConvertible {
    let key: UInt64

    var description: String { "host value \(key) is no longer registered" }
}

private func completeHostCall(
    callId: UInt32,
    outcome: BamlBridge_Cffi_V1_HostCallCompletion.OneOf_Outcome
) {
    var completion = BamlBridge_Cffi_V1_HostCallCompletion()
    completion.outcome = outcome
    let payload: Data
    do {
        payload = try completion.serializedData()
    } catch {
        switch outcome {
        case .returned(let value), .thrown(let value): releaseInbound(value)
        case .raised(let exception): HostCallableRegistry.shared.release(exception.handle, count: 1)
        case .contractViolation, .bridgeFailure: break
        }
        var failure = BamlBridge_Cffi_V1_HostCallCompletion()
        failure.outcome = .bridgeFailure("the callback's completion could not be serialized: \(error)")
        payload = (try? failure.serializedData()) ?? Data()
    }
    BamlNativeThread.shared.run {
        payload.withUnsafeBytes { buf in
            BamlApi.completeHostCall(
                callId,
                buf.baseAddress?.assumingMemoryBound(to: Int8.self),
                buf.count
            )
        }
    }
}

enum HostInvocationScope {
    @TaskLocal static var current: BamlInvocationCapture?
}

func releaseControlValue(_ value: BamlBridge_Cffi_V1_BamlOutboundValue) {
    for row in engineRows(value) {
        switch row {
        case .handle(let key), .pin(let key), .typeValue(let key): _ = BamlApi.handleRelease(key)
        }
    }
}

private final class HostInvocationFrame: @unchecked Sendable {
    let wire: BamlBridge_Cffi_V1_HostInvocation
    let capture: BamlInvocationCapture
    init(_ wire: BamlBridge_Cffi_V1_HostInvocation) {
        self.wire = wire
        capture = BamlInvocationCapture(state: BamlHandle(key: wire.effectiveState, handleType: .invocationState), cancel: wire.cancel)
    }

}

private final class HostInvocationTasks: @unchecked Sendable {
    static let shared = HostInvocationTasks()
    private let lock = NSLock()
    private var tasks: [UInt32: Task<Void, Never>] = [:]
    func launch(_ frame: HostInvocationFrame) {
        lock.lock()
        let task = Task.detached {
            await HostInvocationScope.$current.withValue(frame.capture) {
                await HostCallableRegistry.shared.dispatch(key: frame.wire.hostValueKey, callId: frame.wire.callbackID, argsData: frame.wire.applicationArgs)
            }
            self.remove(frame.wire.callbackID)
        }
        tasks[frame.wire.callbackID] = task
        lock.unlock()
    }
    func cancel(_ id: UInt32) {
        lock.lock()
        let task = tasks[id]
        lock.unlock()
        task?.cancel()
    }
    private func remove(_ id: UInt32) {
        lock.lock()
        tasks.removeValue(forKey: id)
        lock.unlock()
    }
}

let bamlHostDispatch: BamlHostDispatchV2 = { request, length in
    guard let request, length <= Int.max,
        let wire = try? BamlBridge_Cffi_V1_HostInvocation(serializedBytes: Data(bytes: request, count: Int(length))) else { return }
    HostInvocationTasks.shared.launch(HostInvocationFrame(wire))
}

let bamlHostCancel: BamlHostCancel = { callbackID in
    HostInvocationTasks.shared.cancel(callbackID)
}

let bamlHostRelease: BamlHostReleaseCallback = { key, count in
    HostCallableRegistry.shared.release(key, count: count)
}

func rehydrateHostError(_ payload: BamlBridge_Cffi_V1_BamlOutboundValue) -> (any Error)? {
    var current = payload
    while case .unionVariantValue(let variant) = current.value {
        current = variant.value
    }
    guard case .classValue(let cls) = current.value, cls.name == "baml.errors.HostCallable" else {
        return nil
    }
    for entry in cls.fields where entry.key == "_handle" {
        if case .handleValue(let handle) = entry.value.value,
            BamlHandle.keySpace(of: handle.handleType) == .host,
            case .opaqueError(let original) = HostCallableRegistry.shared.lookup(handle.key)
        {
            return original
        }
    }
    return nil
}

func restate(_ value: BamlBridge_Cffi_V1_BamlOutboundValue) throws(BamlHostFault) -> BamlBridge_Cffi_V1_InboundValue {
    var restated = BamlBridge_Cffi_V1_InboundValue()
    guard let arm = value.value else { return restated }
    switch arm {
    case .nullValue: break
    case .stringValue(let string): restated.stringValue = string
    case .intValue(let int): restated.intValue = int
    case .floatValue(let float): restated.floatValue = float
    case .boolValue(let bool): restated.boolValue = bool
    case .bigintValue(let bigint): restated.bigintValue = bigint
    case .uint8ArrayValue(let bytes): restated.uint8ArrayValue = bytes
    case .mediaValue(let media): restated.mediaValue = media
    case .promptAstValue(let prompt): restated.promptAstValue = prompt
    case .literalValue(let literal):
        switch literal.literal {
        case .stringValue(let string)?: restated.stringValue = string
        case .intValue(let int)?: restated.intValue = int
        case .boolValue(let bool)?: restated.boolValue = bool
        case .bigintValue(let bigint)?: restated.bigintValue = bigint
        case .floatValue?, nil:
            throw BamlHostFault(message: "a float literal value cannot be restated")
        }
    case .enumValue(let enumValue):
        guard !enumValue.isDynamic else {
            throw BamlHostFault(message: "a value of the runtime enum `\(enumValue.name)` cannot be restated")
        }
        var inbound = BamlBridge_Cffi_V1_InboundEnumValue()
        inbound.name = enumValue.name
        inbound.value = enumValue.value
        restated.enumValue = inbound
    case .unionVariantValue(let variant):
        return try restate(variant.value)
    case .tyValue(let ty):
        try requireNamedHeads(ty)
        restated.tyValue = ty
    case .handleValue(let handle):
        var inbound = BamlBridge_Cffi_V1_BamlHandle()
        inbound.handleType = handle.handleType
        inbound.key = handle.key
        switch BamlHandle.keySpace(of: handle.handleType) {
        case .engine:
            let status = BamlApi.handleClone(handle.key, &inbound.key)
            guard status == BAML_CFFI_STATUS_OK.rawValue else {
                throw BamlHostFault(message: "handle_clone failed with status \(status)")
            }
        case .host:
            do throws(BamlHostKeyGone) {
                try HostCallableRegistry.shared.sendAgain(handle.key)
            } catch {
                throw BamlHostFault(message: error.description)
            }
        }
        restated.handle = inbound
    case .listValue(let list):
        guard list.hasItemType else {
            throw BamlHostFault(message: "a list without its item type cannot be restated")
        }
        try requireNamedHeads(list.itemType)
        var items: [BamlBridge_Cffi_V1_InboundValue] = []
        items.reserveCapacity(list.items.count)
        do throws(BamlHostFault) {
            for item in list.items { items.append(try restate(item)) }
        } catch {
            items.forEach(releaseInbound)
            throw error
        }
        restated.valueType = BamlTypeDescriptor.list(BamlTypeDescriptor(list.itemType)).raw
        restated.listValue.values = items
    case .tupleValue(let tuple):
        guard tuple.hasTupleType,
            case .tuple(let slots)? = tuple.tupleType.ty,
            slots.items.count == tuple.items.count
        else {
            throw BamlHostFault(message: "a tuple without its tuple type cannot be restated")
        }
        try requireNamedHeads(tuple.tupleType)
        var items: [BamlBridge_Cffi_V1_InboundValue] = []
        items.reserveCapacity(tuple.items.count)
        do throws(BamlHostFault) {
            for item in tuple.items { items.append(try restate(item)) }
        } catch {
            items.forEach(releaseInbound)
            throw error
        }
        restated.valueType = tuple.tupleType
        restated.listValue.values = items
    case .mapValue(let map):
        guard map.hasKeyType, map.hasValueType, map.keyType == BamlTypeDescriptor.string.raw else {
            throw BamlHostFault(message: "a map keyed by other than strings cannot be restated")
        }
        try requireNamedHeads(map.valueType)
        var entries: [BamlBridge_Cffi_V1_InboundMapEntry] = []
        entries.reserveCapacity(map.entries.count)
        do throws(BamlHostFault) {
            for entry in map.entries {
                var inbound = BamlBridge_Cffi_V1_InboundMapEntry()
                inbound.stringKey = entry.key
                inbound.value = try restate(entry.value)
                entries.append(inbound)
            }
        } catch {
            for entry in entries { releaseInbound(entry.value) }
            throw error
        }
        restated.valueType = BamlTypeDescriptor.map(
            key: .string,
            value: BamlTypeDescriptor(map.valueType)
        ).raw
        restated.mapValue.entries = entries
    case .classValue(let cls):
        for argument in cls.typeArgs { try requireNamedHeads(argument) }
        var fields: [BamlBridge_Cffi_V1_InboundMapEntry] = []
        fields.reserveCapacity(cls.fields.count)
        do throws(BamlHostFault) {
            for field in cls.fields {
                var inbound = BamlBridge_Cffi_V1_InboundMapEntry()
                inbound.stringKey = field.key
                inbound.value = try restate(field.value)
                fields.append(inbound)
            }
        } catch {
            for field in fields { releaseInbound(field.value) }
            throw error
        }
        var classType = BamlBridge_Cffi_V1_BamlTyClass()
        classType.name = cls.name
        classType.typeArgs = cls.typeArgs
        restated.valueType.classTy = classType
        restated.classValue.fields = fields
    }
    return restated
}

private func requireNamedHeads(_ ty: BamlBridge_Cffi_V1_BamlTy) throws(BamlHostFault) {
    var unnamed = false
    forEachHead(ty) { head in
        switch head {
        case .name: break
        case .live, .anonymousLabel: unnamed = true
        }
    }
    guard !unnamed else {
        throw BamlHostFault(message: "a value of a runtime declaration cannot be restated")
    }
}
