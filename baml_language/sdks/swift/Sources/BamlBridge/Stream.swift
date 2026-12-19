import Foundation

public enum BamlStreamNext<Value> {
    case value(Value)
    case finished
}

extension BamlStreamNext: Sendable where Value: Sendable {}
extension BamlStreamNext: Equatable where Value: Equatable {}

public final class BamlStream<Value>: @unchecked Sendable {
    private static var doneFQN: String { "ai.stream.Done" }

    public let handle: BamlHandle
    public let bamlClassFQN: String
    private let decodeValue: (BamlOutboundValue) throws -> Value

    public convenience init(handle: BamlHandle) where Value: BamlDecodable {
        self.init(handle: handle, decodeValue: Value._bamlDecode)
    }

    init(handle: BamlHandle, decodeValue: @escaping (BamlOutboundValue) throws -> Value) {
        guard let classFQN = handle.classFQN, !classFQN.isEmpty else {
            preconditionFailure("tagged stream handle is missing its carried BAML class identity")
        }
        self.handle = handle
        self.bamlClassFQN = classFQN
        self.decodeValue = decodeValue
    }

    var nextFQN: String { "\(bamlClassFQN).next" }
    var finalFQN: String { "\(bamlClassFQN).final" }

    public func nextSync() throws -> BamlStreamNext<Value> {
        try interpretNext(
            BamlRuntime.shared.callRawSync(nextFQN, args: [BamlArgument("self", handle: handle)])
        )
    }

    public func next() async throws -> BamlStreamNext<Value> {
        try interpretNext(
            await BamlRuntime.shared.callRaw(nextFQN, args: [BamlArgument("self", handle: handle)])
        )
    }

    public func finalSync() throws -> Value {
        try decodeValue(BamlRuntime.shared.callRawSync(finalFQN, args: [BamlArgument("self", handle: handle)]))
    }

    public func final() async throws -> Value {
        try decodeValue(await BamlRuntime.shared.callRaw(finalFQN, args: [BamlArgument("self", handle: handle)]))
    }

    private func interpretNext(_ raw: BamlOutboundValue) throws -> BamlStreamNext<Value> {
        if raw.wireClassFQN() == Self.doneFQN {
            return .finished
        }
        return .value(try decodeValue(raw))
    }
}

extension BamlStream: Equatable {
    public static func == (lhs: BamlStream, rhs: BamlStream) -> Bool {
        lhs.handle == rhs.handle
    }
}

extension BamlStream: BamlLeafEncodable {
    public func _bamlEncode(as _: BamlSlot<BamlStream<Value>>) throws -> BamlInboundValue {
        try handle._bamlEncode(as: ._leaf(.unknown))
    }
}

extension BamlStream: BamlTyped where Value: BamlTyped {
    public static var _bamlSlot: BamlSlot<BamlStream<Value>> {
        BamlSlots.stream("ai.stream.Stream", Value._bamlSlot)
    }
}

extension BamlSlots {
    public static func stream<Value>(
        _ fqn: String,
        _ value: BamlSlot<Value>
    ) -> BamlSlot<BamlStream<Value>> {
        let type = BamlTypeDescriptor.classType(fqn, typeArguments: [value.type])
        let codec = BamlSlotCodec(
            encode: { try ($0 as! BamlStream<Value>)._bamlEncode(as: ._leaf(type)) },
            decode: { try BamlStream<Value>.decode($0, decodeValue: value._bamlDecode) },
            equal: { ($0 as! BamlStream<Value>) == ($1 as! BamlStream<Value>) }
        )
        return BamlSlot(BamlSlotNode(type: type, shape: .leaf, codec: codec))
    }
}

extension BamlStream: BamlDecodable {
    public static func _bamlDecode(_ value: BamlOutboundValue) throws -> BamlStream<Value> {
        try decode(value) { try decodeOwn($0, as: Value.self) }
    }

    static func decode(
        _ value: BamlOutboundValue,
        decodeValue: @escaping (BamlOutboundValue) throws -> Value
    ) throws -> BamlStream<Value> {
        let handle = try BamlHandle._bamlDecode(value)
        guard handle.handleType == .adtTaggedHeapHandle else {
            throw BamlDecodeError.typeMismatch(
                expected: "stream (tagged heap handle)",
                got: "handle type \(handle.handleType)"
            )
        }
        guard handle.classFQN?.isEmpty == false else {
            throw BamlDecodeError.typeMismatch(
                expected: "stream handle carrying its BAML class identity",
                got: "tagged handle without a class type"
            )
        }
        return BamlStream(handle: handle, decodeValue: decodeValue)
    }
}
