import Foundation

public final class BamlFunctionSpec<Final>: @unchecked Sendable {
    private let handle: BamlHandle
    private let decodeFinal: (BamlOutboundValue) throws -> Final

    init(handle: BamlHandle, decodeFinal: @escaping (BamlOutboundValue) throws -> Final) {
        self.handle = handle
        self.decodeFinal = decodeFinal
    }

    public func callSync(
        client: (any BamlTyped)? = nil,
        onEvent: BamlHostCallable? = nil
    ) throws -> Final {
        try decodeFinal(BamlRuntime.shared.callRawSync(
            "ai.FunctionSpec.call",
            args: [BamlArgument("self", handle: handle), BamlArgument("client", client), BamlArgument("on_event", onEvent)]
        ))
    }

    public func call(
        client: (any BamlTyped)? = nil,
        onEvent: BamlHostCallable? = nil
    ) async throws -> Final {
        try decodeFinal(await BamlRuntime.shared.callRaw(
            "ai.FunctionSpec.call",
            args: [BamlArgument("self", handle: handle), BamlArgument("client", client), BamlArgument("on_event", onEvent)]
        ))
    }

    public func parseSync(json: String) throws -> Final {
        try decodeFinal(BamlRuntime.shared.callRawSync(
            "ai.FunctionSpec.parse",
            args: [BamlArgument("self", handle: handle), BamlArgument("json", json, as: String._bamlSlot)]
        ))
    }

    public func parse(json: String) async throws -> Final {
        try decodeFinal(await BamlRuntime.shared.callRaw(
            "ai.FunctionSpec.parse",
            args: [BamlArgument("self", handle: handle), BamlArgument("json", json, as: String._bamlSlot)]
        ))
    }

    public func promptSync() throws -> BamlPrompt {
        try BamlRuntime.shared.callSync("ai.FunctionSpec.prompt", args: [BamlArgument("self", handle: handle)])
    }

    public func prompt() async throws -> BamlPrompt {
        try await BamlRuntime.shared.call("ai.FunctionSpec.prompt", args: [BamlArgument("self", handle: handle)])
    }

    public func buildRequestSync<Request: BamlDecodable>(
        as _: Request.Type = Request.self,
        client: (any BamlTyped)? = nil
    ) throws -> Request {
        try BamlRuntime.shared.callSync(
            "ai.FunctionSpec.build_request",
            args: [BamlArgument("self", handle: handle), BamlArgument("client", client)]
        )
    }

    public func buildRequest<Request: BamlDecodable>(
        as _: Request.Type = Request.self,
        client: (any BamlTyped)? = nil
    ) async throws -> Request {
        try await BamlRuntime.shared.call(
            "ai.FunctionSpec.build_request",
            args: [BamlArgument("self", handle: handle), BamlArgument("client", client)]
        )
    }

    public func nameSync() throws -> String {
        try BamlRuntime.shared.callSync("ai.FunctionSpec.name", args: [BamlArgument("self", handle: handle)])
    }

    public func name() async throws -> String {
        try await BamlRuntime.shared.call("ai.FunctionSpec.name", args: [BamlArgument("self", handle: handle)])
    }
}

extension BamlFunctionSpec: Equatable {
    public static func == (lhs: BamlFunctionSpec, rhs: BamlFunctionSpec) -> Bool {
        lhs.handle == rhs.handle
    }
}

extension BamlFunctionSpec: BamlLeafEncodable {
    public func _bamlEncode(as _: BamlSlot<BamlFunctionSpec<Final>>) throws -> BamlInboundValue {
        try handle._bamlEncode(as: ._leaf(.unknown))
    }
}

extension BamlFunctionSpec: BamlTyped where Final: BamlTyped {
    public static var _bamlSlot: BamlSlot<BamlFunctionSpec<Final>> {
        BamlSlots.functionSpec("ai.FunctionSpec", Final._bamlSlot)
    }
}

extension BamlSlots {
    public static func functionSpec<Final>(
        _ fqn: String,
        _ final: BamlSlot<Final>
    ) -> BamlSlot<BamlFunctionSpec<Final>> {
        let type = BamlTypeDescriptor.classType(fqn, typeArguments: [final.type])
        let codec = BamlSlotCodec(
            encode: { try ($0 as! BamlFunctionSpec<Final>)._bamlEncode(as: ._leaf(type)) },
            decode: { try BamlFunctionSpec<Final>.decode($0, decodeFinal: final._bamlDecode) },
            equal: { ($0 as! BamlFunctionSpec<Final>) == ($1 as! BamlFunctionSpec<Final>) }
        )
        return BamlSlot(BamlSlotNode(type: type, shape: .leaf, codec: codec))
    }
}

extension BamlFunctionSpec: BamlDecodable {
    public static func _bamlDecode(
        _ value: BamlOutboundValue
    ) throws -> BamlFunctionSpec<Final> {
        try decode(value) { try decodeOwn($0, as: Final.self) }
    }

    static func decode(
        _ value: BamlOutboundValue,
        decodeFinal: @escaping (BamlOutboundValue) throws -> Final
    ) throws -> BamlFunctionSpec<Final> {
        let handle = try BamlHandle._bamlDecode(value)
        guard handle.handleType == .adtFunctionSpec else {
            throw BamlDecodeError.typeMismatch(
                expected: "FunctionSpec handle",
                got: "handle type \(handle.handleType)"
            )
        }
        return BamlFunctionSpec(handle: handle, decodeFinal: decodeFinal)
    }
}
