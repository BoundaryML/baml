// swiftlint:disable all

import SwiftProtobuf

fileprivate nonisolated struct _GeneratedWithProtocGenSwiftVersion: SwiftProtobuf.ProtobufAPIVersionCheck {
  struct _2: SwiftProtobuf.ProtobufAPIVersion_2 {}
  typealias Version = _2
}

nonisolated enum BamlBridge_Cffi_V1_BamlHandleType: SwiftProtobuf.Enum, Swift.CaseIterable {
  typealias RawValue = Int
  case handleUnspecified

  case untaggedBexHeap
  case functionRef
  case adtMediaImage
  case adtMediaAudio
  case adtMediaVideo
  case adtMediaPdf
  case adtPromptAst
  case adtTaggedHeapHandle

  case hostValueCallable

  case hostValueOpaque

  case adtFunctionSpec

  case adtRuntimeValue

  case invocationState
  case traceReservation

  case hostValuePin
  case UNRECOGNIZED(Int)

  init() {
    self = .handleUnspecified
  }

  init?(rawValue: Int) {
    switch rawValue {
    case 0: self = .handleUnspecified
    case 2: self = .untaggedBexHeap
    case 5: self = .functionRef
    case 6: self = .adtMediaImage
    case 7: self = .adtMediaAudio
    case 8: self = .adtMediaVideo
    case 9: self = .adtMediaPdf
    case 11: self = .adtPromptAst
    case 14: self = .adtTaggedHeapHandle
    case 15: self = .hostValueCallable
    case 16: self = .hostValueOpaque
    case 17: self = .adtFunctionSpec
    case 18: self = .adtRuntimeValue
    case 19: self = .invocationState
    case 20: self = .traceReservation
    case 21: self = .hostValuePin
    default: self = .UNRECOGNIZED(rawValue)
    }
  }

  var rawValue: Int {
    switch self {
    case .handleUnspecified: return 0
    case .untaggedBexHeap: return 2
    case .functionRef: return 5
    case .adtMediaImage: return 6
    case .adtMediaAudio: return 7
    case .adtMediaVideo: return 8
    case .adtMediaPdf: return 9
    case .adtPromptAst: return 11
    case .adtTaggedHeapHandle: return 14
    case .hostValueCallable: return 15
    case .hostValueOpaque: return 16
    case .adtFunctionSpec: return 17
    case .adtRuntimeValue: return 18
    case .invocationState: return 19
    case .traceReservation: return 20
    case .hostValuePin: return 21
    case .UNRECOGNIZED(let i): return i
    }
  }

  static let allCases: [BamlBridge_Cffi_V1_BamlHandleType] = [
    .handleUnspecified,
    .untaggedBexHeap,
    .functionRef,
    .adtMediaImage,
    .adtMediaAudio,
    .adtMediaVideo,
    .adtMediaPdf,
    .adtPromptAst,
    .adtTaggedHeapHandle,
    .hostValueCallable,
    .hostValueOpaque,
    .adtFunctionSpec,
    .adtRuntimeValue,
    .invocationState,
    .traceReservation,
    .hostValuePin,
  ]

}

nonisolated struct BamlBridge_Cffi_V1_BamlHandle: Sendable {

  var key: UInt64 = 0

  var handleType: BamlBridge_Cffi_V1_BamlHandleType = .handleUnspecified

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

fileprivate nonisolated let _protobuf_package = "baml_bridge.cffi.v1"

nonisolated extension BamlBridge_Cffi_V1_BamlHandleType: SwiftProtobuf._ProtoNameProviding {
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{2}\0HANDLE_UNSPECIFIED\0\u{2}\u{2}UNTAGGED_BEX_HEAP\0\u{2}\u{3}FUNCTION_REF\0\u{1}ADT_MEDIA_IMAGE\0\u{1}ADT_MEDIA_AUDIO\0\u{1}ADT_MEDIA_VIDEO\0\u{1}ADT_MEDIA_PDF\0\u{2}\u{2}ADT_PROMPT_AST\0\u{2}\u{3}ADT_TAGGED_HEAP_HANDLE\0\u{1}HOST_VALUE_CALLABLE\0\u{1}HOST_VALUE_OPAQUE\0\u{1}ADT_FUNCTION_SPEC\0\u{1}ADT_RUNTIME_VALUE\0\u{1}INVOCATION_STATE\0\u{1}TRACE_RESERVATION\0\u{1}HOST_VALUE_PIN\0")
}

nonisolated extension BamlBridge_Cffi_V1_BamlHandle: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlHandle"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}key\0\u{3}handle_type\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularUInt64Field(value: &self.key) }()
      case 2: try { try decoder.decodeSingularEnumField(value: &self.handleType) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if self.key != 0 {
      try visitor.visitSingularUInt64Field(value: self.key, fieldNumber: 1)
    }
    if self.handleType != .handleUnspecified {
      try visitor.visitSingularEnumField(value: self.handleType, fieldNumber: 2)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlHandle, rhs: BamlBridge_Cffi_V1_BamlHandle) -> Bool {
    if lhs.key != rhs.key {return false}
    if lhs.handleType != rhs.handleType {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}
