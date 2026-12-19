import CBamlBridge
import Foundation

public final class BamlHandle: @unchecked Sendable {
    let key: UInt64
    let handleType: BamlBridge_Cffi_V1_BamlHandleType
    let classFQN: String?
    let portableMedia: BamlBridge_Cffi_V1_BamlValueMedia?

    init(
        key: UInt64,
        handleType: BamlBridge_Cffi_V1_BamlHandleType,
        classFQN: String? = nil,
        portableMedia: BamlBridge_Cffi_V1_BamlValueMedia? = nil
    ) {
        self.key = key
        self.handleType = handleType
        self.classFQN = classFQN
        self.portableMedia = portableMedia
    }

    deinit {
        switch keySpace {
        case .engine: _ = BamlApi.handleRelease(key)
        case .host: break
        }
    }
}

extension BamlHandle: Equatable {
    public static func == (lhs: BamlHandle, rhs: BamlHandle) -> Bool {
        lhs.keySpace == rhs.keySpace && lhs.key == rhs.key
    }
}

extension BamlHandle {
    enum KeySpace: Equatable {
        case engine
        case host
    }

    var keySpace: KeySpace {
        Self.keySpace(of: handleType)
    }

    static func keySpace(of handleType: BamlBridge_Cffi_V1_BamlHandleType) -> KeySpace {
        switch handleType {
        case .hostValueCallable, .hostValueOpaque:
            return .host
        case .handleUnspecified, .untaggedBexHeap, .functionRef, .adtMediaImage,
            .adtMediaAudio, .adtMediaVideo, .adtMediaPdf, .adtPromptAst,
            .adtTaggedHeapHandle, .adtFunctionSpec, .adtRuntimeValue, .invocationState,
            .traceReservation, .hostValuePin, .UNRECOGNIZED:
            return .engine
        }
    }
}

extension BamlHandle: BamlLeafEncodable {
    public func _bamlEncode(as _: BamlSlot<BamlHandle>) throws -> BamlInboundValue {
        if let portableMedia {
            return BamlMedia.encodePortable(portableMedia)
        }
        var wireKey: UInt64 = key
        switch keySpace {
        case .engine:
            let status = BamlApi.handleClone(key, &wireKey)
            guard status == BAML_CFFI_STATUS_OK.rawValue else {
                throw BamlBridgeFailure(message: "handle_clone failed with status \(status)")
            }
        case .host:
            do throws(BamlHostKeyGone) {
                try HostCallableRegistry.shared.sendAgain(key)
            } catch {
                throw BamlBridgeFailure(message: error.description)
            }
        }
        var handle = BamlBridge_Cffi_V1_BamlHandle()
        handle.key = wireKey
        handle.handleType = handleType
        var v = BamlBridge_Cffi_V1_InboundValue()
        v.handle = handle
        return BamlInboundValue(v)
    }
}

extension BamlHandle: BamlDecodable {
    public static func _bamlDecode(_ value: BamlOutboundValue) throws -> BamlHandle {
        let raw = value.normalized
        if case .mediaValue(let media) = raw.value {
            return try BamlMedia.decodePortable(media)
        }
        guard case .handleValue(let handle) = raw.value else {
            throw BamlDecodeError.typeMismatch(expected: "handle", got: wireArmName(raw))
        }
        switch handle.handleType {
        case .handleUnspecified:
            throw BamlDecodeError.typeMismatch(expected: "tagged handle", got: "HANDLE_UNSPECIFIED")
        case .hostValuePin:
            throw BamlDecodeError.typeMismatch(expected: "tagged handle", got: "HOST_VALUE_PIN, which is never a value")
        default:
            break
        }
        let classFQN: String?
        if handle.hasTy, case .classTy(let classType)? = handle.ty.ty,
           case .name(let fqn)? = classType.head, !fqn.isEmpty
        {
            classFQN = fqn
        } else {
            classFQN = nil
        }
        let portableMedia: BamlBridge_Cffi_V1_BamlValueMedia?
        if BamlMedia.isPortableHandle(handle.handleType) {
            portableMedia = try BamlMedia.snapshotPortable(
                key: handle.key,
                handleType: handle.handleType
            )
        } else {
            portableMedia = nil
        }
        return BamlHandle(
            key: handle.key,
            handleType: handle.handleType,
            classFQN: classFQN,
            portableMedia: portableMedia
        )
    }
}

extension BamlHandle {
    public static func _bamlDecodeOpaque(
        _ value: BamlOutboundValue,
        of fqn: String
    ) throws -> BamlHandle {
        let handle = try _bamlDecode(value)
        guard handle.handleType == .adtRuntimeValue, handle.classFQN == fqn else {
            throw BamlDecodeError.typeMismatch(
                expected: "\(fqn) instance (runtime value handle)",
                got: "handle type \(handle.handleType) of \(handle.classFQN ?? "no class")"
            )
        }
        return handle
    }
}

extension Optional where Wrapped == BamlHandle {
}

public final class BamlFunctionHandle: @unchecked Sendable {
    private let handle: BamlHandle
    public let parameterNames: [String]

    private init(handle: BamlHandle, parameterNames: [String]) {
        self.handle = handle
        self.parameterNames = parameterNames
    }

    public static func decode(_ value: BamlOutboundValue) throws -> BamlFunctionHandle {
        let raw = value.normalized
        guard case .handleValue(let outbound) = raw.value,
              outbound.handleType == .functionRef,
              outbound.key != 0
        else {
            throw BamlDecodeError.typeMismatch(expected: "function", got: wireArmName(raw))
        }
        let handle = BamlHandle(key: outbound.key, handleType: outbound.handleType)
        guard outbound.hasTy,
              case .function(let functionType)? = outbound.ty.ty
        else {
            throw BamlDecodeError.typeMismatch(expected: "function", got: wireArmName(raw))
        }
        let names = functionType.params.enumerated().map { index, parameter in
            parameter.hasName && !parameter.name.isEmpty ? parameter.name : "arg\(index)"
        }
        return BamlFunctionHandle(
            handle: handle,
            parameterNames: names
        )
    }

    public func callRaw(
        args: [BamlArgument],
        baml: BamlInvocationOptions = .init()
    ) async throws -> BamlOutboundValue {
        try await BamlRuntime.shared.callHandleRaw(handle.key, args: args, baml: baml)
    }
    public func callRawSync(args: [BamlArgument], baml: BamlInvocationOptions = .init()) throws -> BamlOutboundValue {
        try BamlRuntime.shared.callHandleRawSync(handle.key, args: args, baml: baml)
    }

}
