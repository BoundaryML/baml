public struct BamlError: Error {
    public let message: String
    public let className: String?
    public let bamlTrace: [String]
    public let payload: BamlOutboundValue?

    public init(
        message: String,
        className: String? = nil,
        bamlTrace: [String] = [],
        payload: BamlOutboundValue? = nil
    ) {
        self.message = message
        self.className = className
        self.bamlTrace = bamlTrace
        self.payload = payload
    }

    public func value<T: BamlDecodable>(as type: T.Type) throws -> T {
        guard let payload else {
            throw BamlDecodeError.unsupported("thrown value has no payload")
        }
        return try T._bamlDecode(payload)
    }

    public func value<T>(as slot: BamlSlot<T>) throws -> T {
        guard let payload else {
            throw BamlDecodeError.unsupported("thrown value has no payload")
        }
        return try slot._bamlDecode(payload)
    }
}

extension BamlError {
    static func invalidArgument(_ message: String) -> BamlError {
        var field = BamlBridge_Cffi_V1_BamlOutboundMapEntry()
        field.key = "message"
        field.value.stringValue = message
        var cls = BamlBridge_Cffi_V1_BamlValueClass()
        cls.name = "baml.errors.InvalidArgument"
        cls.fields = [field]
        var value = BamlBridge_Cffi_V1_BamlOutboundValue()
        value.classValue = cls
        return bamlError(from: value, trace: [])
    }
}

public struct BamlPanic: Error {
    public let message: String
    public let className: String?
    public let bamlTrace: [String]
    public let payload: BamlOutboundValue?

    public init(
        message: String,
        className: String? = nil,
        bamlTrace: [String] = [],
        payload: BamlOutboundValue? = nil
    ) {
        self.message = message
        self.className = className
        self.bamlTrace = bamlTrace
        self.payload = payload
    }

    public func value<T: BamlDecodable>(as type: T.Type) throws -> T {
        guard let payload else {
            throw BamlDecodeError.unsupported("panic value has no payload")
        }
        return try T._bamlDecode(payload)
    }
}

public struct BamlBridgeFailure: Error, CustomStringConvertible {
    public let message: String

    public var description: String { "BAML bridge failure: \(message)" }
}
