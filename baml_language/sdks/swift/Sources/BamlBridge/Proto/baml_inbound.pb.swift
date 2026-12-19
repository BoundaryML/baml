// swiftlint:disable all

#if canImport(FoundationEssentials)
import FoundationEssentials
#else
import Foundation
#endif
import SwiftProtobuf

fileprivate nonisolated struct _GeneratedWithProtocGenSwiftVersion: SwiftProtobuf.ProtobufAPIVersionCheck {
  struct _2: SwiftProtobuf.ProtobufAPIVersion_2 {}
  typealias Version = _2
}

nonisolated enum BamlBridge_Cffi_V1_TraceMode: SwiftProtobuf.Enum, Swift.CaseIterable {
  typealias RawValue = Int
  case unspecified
  case hidden
  case timing
  case span
  case UNRECOGNIZED(Int)

  init() {
    self = .unspecified
  }

  init?(rawValue: Int) {
    switch rawValue {
    case 0: self = .unspecified
    case 1: self = .hidden
    case 2: self = .timing
    case 3: self = .span
    default: self = .UNRECOGNIZED(rawValue)
    }
  }

  var rawValue: Int {
    switch self {
    case .unspecified: return 0
    case .hidden: return 1
    case .timing: return 2
    case .span: return 3
    case .UNRECOGNIZED(let i): return i
    }
  }

  static let allCases: [BamlBridge_Cffi_V1_TraceMode] = [
    .unspecified,
    .hidden,
    .timing,
    .span,
  ]

}

nonisolated struct BamlBridge_Cffi_V1_InboundValue: Sendable {

  var valueType: BamlBridge_Cffi_V1_BamlTy {
    get {_valueType ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_valueType = newValue}
  }
  var hasValueType: Bool {self._valueType != nil}
  mutating func clearValueType() {self._valueType = nil}

  var value: BamlBridge_Cffi_V1_InboundValue.OneOf_Value? = nil

  var stringValue: String {
    get {
      if case .stringValue(let v)? = value {return v}
      return String()
    }
    set {value = .stringValue(newValue)}
  }

  var intValue: Int64 {
    get {
      if case .intValue(let v)? = value {return v}
      return 0
    }
    set {value = .intValue(newValue)}
  }

  var floatValue: Double {
    get {
      if case .floatValue(let v)? = value {return v}
      return 0
    }
    set {value = .floatValue(newValue)}
  }

  var boolValue: Bool {
    get {
      if case .boolValue(let v)? = value {return v}
      return false
    }
    set {value = .boolValue(newValue)}
  }

  var listValue: BamlBridge_Cffi_V1_InboundListValue {
    get {
      if case .listValue(let v)? = value {return v}
      return BamlBridge_Cffi_V1_InboundListValue()
    }
    set {value = .listValue(newValue)}
  }

  var mapValue: BamlBridge_Cffi_V1_InboundMapValue {
    get {
      if case .mapValue(let v)? = value {return v}
      return BamlBridge_Cffi_V1_InboundMapValue()
    }
    set {value = .mapValue(newValue)}
  }

  var classValue: BamlBridge_Cffi_V1_InboundClassValue {
    get {
      if case .classValue(let v)? = value {return v}
      return BamlBridge_Cffi_V1_InboundClassValue()
    }
    set {value = .classValue(newValue)}
  }

  var enumValue: BamlBridge_Cffi_V1_InboundEnumValue {
    get {
      if case .enumValue(let v)? = value {return v}
      return BamlBridge_Cffi_V1_InboundEnumValue()
    }
    set {value = .enumValue(newValue)}
  }

  var handle: BamlBridge_Cffi_V1_BamlHandle {
    get {
      if case .handle(let v)? = value {return v}
      return BamlBridge_Cffi_V1_BamlHandle()
    }
    set {value = .handle(newValue)}
  }

  var uint8ArrayValue: Data {
    get {
      if case .uint8ArrayValue(let v)? = value {return v}
      return Data()
    }
    set {value = .uint8ArrayValue(newValue)}
  }

  var bigintValue: String {
    get {
      if case .bigintValue(let v)? = value {return v}
      return String()
    }
    set {value = .bigintValue(newValue)}
  }

  var tyValue: BamlBridge_Cffi_V1_BamlTy {
    get {
      if case .tyValue(let v)? = value {return v}
      return BamlBridge_Cffi_V1_BamlTy()
    }
    set {value = .tyValue(newValue)}
  }

  var mediaValue: BamlBridge_Cffi_V1_BamlValueMedia {
    get {
      if case .mediaValue(let v)? = value {return v}
      return BamlBridge_Cffi_V1_BamlValueMedia()
    }
    set {value = .mediaValue(newValue)}
  }

  var promptAstValue: BamlBridge_Cffi_V1_BamlValuePromptAst {
    get {
      if case .promptAstValue(let v)? = value {return v}
      return BamlBridge_Cffi_V1_BamlValuePromptAst()
    }
    set {value = .promptAstValue(newValue)}
  }

  var jsNumberValue: Double {
    get {
      if case .jsNumberValue(let v)? = value {return v}
      return 0
    }
    set {value = .jsNumberValue(newValue)}
  }

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Value: Equatable, Sendable {
    case stringValue(String)
    case intValue(Int64)
    case floatValue(Double)
    case boolValue(Bool)
    case listValue(BamlBridge_Cffi_V1_InboundListValue)
    case mapValue(BamlBridge_Cffi_V1_InboundMapValue)
    case classValue(BamlBridge_Cffi_V1_InboundClassValue)
    case enumValue(BamlBridge_Cffi_V1_InboundEnumValue)
    case handle(BamlBridge_Cffi_V1_BamlHandle)
    case uint8ArrayValue(Data)
    case bigintValue(String)
    case tyValue(BamlBridge_Cffi_V1_BamlTy)
    case mediaValue(BamlBridge_Cffi_V1_BamlValueMedia)
    case promptAstValue(BamlBridge_Cffi_V1_BamlValuePromptAst)
    case jsNumberValue(Double)

  }

  init() {}

  fileprivate var _valueType: BamlBridge_Cffi_V1_BamlTy? = nil
}

nonisolated struct BamlBridge_Cffi_V1_InboundListValue: Sendable {

  var values: [BamlBridge_Cffi_V1_InboundValue] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_InboundMapValue: Sendable {

  var entries: [BamlBridge_Cffi_V1_InboundMapEntry] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_InboundMapEntry: Sendable {

  var key: BamlBridge_Cffi_V1_InboundMapEntry.OneOf_Key? = nil

  var stringKey: String {
    get {
      if case .stringKey(let v)? = key {return v}
      return String()
    }
    set {key = .stringKey(newValue)}
  }

  var intKey: Int64 {
    get {
      if case .intKey(let v)? = key {return v}
      return 0
    }
    set {key = .intKey(newValue)}
  }

  var boolKey: Bool {
    get {
      if case .boolKey(let v)? = key {return v}
      return false
    }
    set {key = .boolKey(newValue)}
  }

  var enumKey: BamlBridge_Cffi_V1_InboundEnumValue {
    get {
      if case .enumKey(let v)? = key {return v}
      return BamlBridge_Cffi_V1_InboundEnumValue()
    }
    set {key = .enumKey(newValue)}
  }

  var value: BamlBridge_Cffi_V1_InboundValue {
    get {_value ?? BamlBridge_Cffi_V1_InboundValue()}
    set {_value = newValue}
  }
  var hasValue: Bool {self._value != nil}
  mutating func clearValue() {self._value = nil}

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Key: Equatable, Sendable {
    case stringKey(String)
    case intKey(Int64)
    case boolKey(Bool)
    case enumKey(BamlBridge_Cffi_V1_InboundEnumValue)

  }

  init() {}

  fileprivate var _value: BamlBridge_Cffi_V1_InboundValue? = nil
}

nonisolated struct BamlBridge_Cffi_V1_InboundClassValue: Sendable {

  var fields: [BamlBridge_Cffi_V1_InboundMapEntry] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_InboundEnumValue: Sendable {

  var name: String = String()

  var value: String = String()

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyArg: Sendable {

  var typeVar: String = String()

  var typeValue: BamlBridge_Cffi_V1_BamlTy {
    get {_typeValue ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_typeValue = newValue}
  }
  var hasTypeValue: Bool {self._typeValue != nil}
  mutating func clearTypeValue() {self._typeValue = nil}

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _typeValue: BamlBridge_Cffi_V1_BamlTy? = nil
}

nonisolated struct BamlBridge_Cffi_V1_CallFunctionArgs: @unchecked Sendable {

  var kwargs: [BamlBridge_Cffi_V1_InboundMapEntry] {
    get {_storage._kwargs}
    set {_uniqueStorage()._kwargs = newValue}
  }

  var callID: UInt64 {
    get {_storage._callID}
    set {_uniqueStorage()._callID = newValue}
  }

  var typeArgs: [BamlBridge_Cffi_V1_BamlTyArg] {
    get {_storage._typeArgs}
    set {_uniqueStorage()._typeArgs = newValue}
  }

  var callTarget: OneOf_CallTarget? {
    get {return _storage._callTarget}
    set {_uniqueStorage()._callTarget = newValue}
  }

  var functionName: String {
    get {
      if case .functionName(let v)? = _storage._callTarget {return v}
      return String()
    }
    set {_uniqueStorage()._callTarget = .functionName(newValue)}
  }

  var functionHandle: UInt64 {
    get {
      if case .functionHandle(let v)? = _storage._callTarget {return v}
      return 0
    }
    set {_uniqueStorage()._callTarget = .functionHandle(newValue)}
  }

  var invocation: BamlBridge_Cffi_V1_InvocationOptions {
    get {_storage._invocation ?? BamlBridge_Cffi_V1_InvocationOptions()}
    set {_uniqueStorage()._invocation = newValue}
  }
  var hasInvocation: Bool {_storage._invocation != nil}
  mutating func clearInvocation() {_uniqueStorage()._invocation = nil}

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_CallTarget: Equatable, Sendable {
    case functionName(String)
    case functionHandle(UInt64)

  }

  init() {}

  fileprivate var _storage = _StorageClass.defaultInstance
}

nonisolated struct BamlBridge_Cffi_V1_InvocationOptions: Sendable {

  var trace: BamlBridge_Cffi_V1_TraceSelection {
    get {_trace ?? BamlBridge_Cffi_V1_TraceSelection()}
    set {_trace = newValue}
  }
  var hasTrace: Bool {self._trace != nil}
  mutating func clearTrace() {self._trace = nil}

  var cancel: BamlBridge_Cffi_V1_InboundValue {
    get {_cancel ?? BamlBridge_Cffi_V1_InboundValue()}
    set {_cancel = newValue}
  }
  var hasCancel: Bool {self._cancel != nil}
  mutating func clearCancel() {self._cancel = nil}

  var deadlineNs: UInt64 {
    get {_deadlineNs ?? 0}
    set {_deadlineNs = newValue}
  }
  var hasDeadlineNs: Bool {self._deadlineNs != nil}
  mutating func clearDeadlineNs() {self._deadlineNs = nil}

  var inheritedState: UInt64 = 0

  var hostEnvironment: UInt64 = 0

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _trace: BamlBridge_Cffi_V1_TraceSelection? = nil
  fileprivate var _cancel: BamlBridge_Cffi_V1_InboundValue? = nil
  fileprivate var _deadlineNs: UInt64? = nil
}

nonisolated struct BamlBridge_Cffi_V1_TraceSelection: Sendable {

  var selection: BamlBridge_Cffi_V1_TraceSelection.OneOf_Selection? = nil

  var options: BamlBridge_Cffi_V1_TraceOptions {
    get {
      if case .options(let v)? = selection {return v}
      return BamlBridge_Cffi_V1_TraceOptions()
    }
    set {selection = .options(newValue)}
  }

  var reservation: UInt64 {
    get {
      if case .reservation(let v)? = selection {return v}
      return 0
    }
    set {selection = .reservation(newValue)}
  }

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Selection: Equatable, Sendable {
    case options(BamlBridge_Cffi_V1_TraceOptions)
    case reservation(UInt64)

  }

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_TraceOptions: Sendable {

  var mode: BamlBridge_Cffi_V1_TraceMode {
    get {_mode ?? .unspecified}
    set {_mode = newValue}
  }
  var hasMode: Bool {self._mode != nil}
  mutating func clearMode() {self._mode = nil}

  var inputs: Bool {
    get {_inputs ?? false}
    set {_inputs = newValue}
  }
  var hasInputs: Bool {self._inputs != nil}
  mutating func clearInputs() {self._inputs = nil}

  var output: Bool {
    get {_output ?? false}
    set {_output = newValue}
  }
  var hasOutput: Bool {self._output != nil}
  mutating func clearOutput() {self._output = nil}

  var error: Bool {
    get {_error ?? false}
    set {_error = newValue}
  }
  var hasError: Bool {self._error != nil}
  mutating func clearError() {self._error = nil}

  var distinctID: String {
    get {_distinctID ?? String()}
    set {_distinctID = newValue}
  }
  var hasDistinctID: Bool {self._distinctID != nil}
  mutating func clearDistinctID() {self._distinctID = nil}

  var metadata: Dictionary<String,BamlBridge_Cffi_V1_TraceMetadataValue> = [:]

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _mode: BamlBridge_Cffi_V1_TraceMode? = nil
  fileprivate var _inputs: Bool? = nil
  fileprivate var _output: Bool? = nil
  fileprivate var _error: Bool? = nil
  fileprivate var _distinctID: String? = nil
}

nonisolated struct BamlBridge_Cffi_V1_TraceMetadataValue: Sendable {

  var value: BamlBridge_Cffi_V1_TraceMetadataValue.OneOf_Value? = nil

  var stringValue: String {
    get {
      if case .stringValue(let v)? = value {return v}
      return String()
    }
    set {value = .stringValue(newValue)}
  }

  var intValue: Int64 {
    get {
      if case .intValue(let v)? = value {return v}
      return 0
    }
    set {value = .intValue(newValue)}
  }

  var floatValue: Double {
    get {
      if case .floatValue(let v)? = value {return v}
      return 0
    }
    set {value = .floatValue(newValue)}
  }

  var boolValue: Bool {
    get {
      if case .boolValue(let v)? = value {return v}
      return false
    }
    set {value = .boolValue(newValue)}
  }

  var remove: Bool {
    get {
      if case .remove(let v)? = value {return v}
      return false
    }
    set {value = .remove(newValue)}
  }

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Value: Equatable, Sendable {
    case stringValue(String)
    case intValue(Int64)
    case floatValue(Double)
    case boolValue(Bool)
    case remove(Bool)

  }

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_CallAck: Sendable {

  var response: BamlBridge_Cffi_V1_CallAck.OneOf_Response? = nil

  var error: String {
    get {
      if case .error(let v)? = response {return v}
      return String()
    }
    set {response = .error(newValue)}
  }

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Response: Equatable, Sendable {
    case error(String)

  }

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_HostCallCompletion: Sendable {

  var outcome: BamlBridge_Cffi_V1_HostCallCompletion.OneOf_Outcome? = nil

  var returned: BamlBridge_Cffi_V1_InboundValue {
    get {
      if case .returned(let v)? = outcome {return v}
      return BamlBridge_Cffi_V1_InboundValue()
    }
    set {outcome = .returned(newValue)}
  }

  var thrown: BamlBridge_Cffi_V1_InboundValue {
    get {
      if case .thrown(let v)? = outcome {return v}
      return BamlBridge_Cffi_V1_InboundValue()
    }
    set {outcome = .thrown(newValue)}
  }

  var raised: BamlBridge_Cffi_V1_HostException {
    get {
      if case .raised(let v)? = outcome {return v}
      return BamlBridge_Cffi_V1_HostException()
    }
    set {outcome = .raised(newValue)}
  }

  var contractViolation: String {
    get {
      if case .contractViolation(let v)? = outcome {return v}
      return String()
    }
    set {outcome = .contractViolation(newValue)}
  }

  var bridgeFailure: String {
    get {
      if case .bridgeFailure(let v)? = outcome {return v}
      return String()
    }
    set {outcome = .bridgeFailure(newValue)}
  }

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Outcome: Equatable, Sendable {
    case returned(BamlBridge_Cffi_V1_InboundValue)
    case thrown(BamlBridge_Cffi_V1_InboundValue)
    case raised(BamlBridge_Cffi_V1_HostException)
    case contractViolation(String)
    case bridgeFailure(String)

  }

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_HostException: Sendable {

  var message: String = String()

  var className: String = String()

  var language: String = String()

  var traceback: String {
    get {_traceback ?? String()}
    set {_traceback = newValue}
  }
  var hasTraceback: Bool {self._traceback != nil}
  mutating func clearTraceback() {self._traceback = nil}

  var handle: UInt64 = 0

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _traceback: String? = nil
}

fileprivate nonisolated let _protobuf_package = "baml_bridge.cffi.v1"

nonisolated extension BamlBridge_Cffi_V1_TraceMode: SwiftProtobuf._ProtoNameProviding {
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{2}\0TRACE_MODE_UNSPECIFIED\0\u{1}TRACE_MODE_HIDDEN\0\u{1}TRACE_MODE_TIMING\0\u{1}TRACE_MODE_SPAN\0")
}

nonisolated extension BamlBridge_Cffi_V1_InboundValue: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".InboundValue"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{3}value_type\0\u{3}string_value\0\u{3}int_value\0\u{3}float_value\0\u{3}bool_value\0\u{3}list_value\0\u{3}map_value\0\u{3}class_value\0\u{3}enum_value\0\u{1}handle\0\u{3}uint8array_value\0\u{3}bigint_value\0\u{3}ty_value\0\u{4}\u{2}media_value\0\u{3}prompt_ast_value\0\u{3}js_number_value\0\u{b}ty_def_value\0\u{c}\u{e}\u{1}")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularMessageField(value: &self._valueType) }()
      case 2: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .stringValue(v)
        }
      }()
      case 3: try {
        var v: Int64?
        try decoder.decodeSingularInt64Field(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .intValue(v)
        }
      }()
      case 4: try {
        var v: Double?
        try decoder.decodeSingularDoubleField(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .floatValue(v)
        }
      }()
      case 5: try {
        var v: Bool?
        try decoder.decodeSingularBoolField(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .boolValue(v)
        }
      }()
      case 6: try {
        var v: BamlBridge_Cffi_V1_InboundListValue?
        var hadOneofValue = false
        if let current = self.value {
          hadOneofValue = true
          if case .listValue(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.value = .listValue(v)
        }
      }()
      case 7: try {
        var v: BamlBridge_Cffi_V1_InboundMapValue?
        var hadOneofValue = false
        if let current = self.value {
          hadOneofValue = true
          if case .mapValue(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.value = .mapValue(v)
        }
      }()
      case 8: try {
        var v: BamlBridge_Cffi_V1_InboundClassValue?
        var hadOneofValue = false
        if let current = self.value {
          hadOneofValue = true
          if case .classValue(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.value = .classValue(v)
        }
      }()
      case 9: try {
        var v: BamlBridge_Cffi_V1_InboundEnumValue?
        var hadOneofValue = false
        if let current = self.value {
          hadOneofValue = true
          if case .enumValue(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.value = .enumValue(v)
        }
      }()
      case 10: try {
        var v: BamlBridge_Cffi_V1_BamlHandle?
        var hadOneofValue = false
        if let current = self.value {
          hadOneofValue = true
          if case .handle(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.value = .handle(v)
        }
      }()
      case 11: try {
        var v: Data?
        try decoder.decodeSingularBytesField(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .uint8ArrayValue(v)
        }
      }()
      case 12: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .bigintValue(v)
        }
      }()
      case 13: try {
        var v: BamlBridge_Cffi_V1_BamlTy?
        var hadOneofValue = false
        if let current = self.value {
          hadOneofValue = true
          if case .tyValue(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.value = .tyValue(v)
        }
      }()
      case 15: try {
        var v: BamlBridge_Cffi_V1_BamlValueMedia?
        var hadOneofValue = false
        if let current = self.value {
          hadOneofValue = true
          if case .mediaValue(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.value = .mediaValue(v)
        }
      }()
      case 16: try {
        var v: BamlBridge_Cffi_V1_BamlValuePromptAst?
        var hadOneofValue = false
        if let current = self.value {
          hadOneofValue = true
          if case .promptAstValue(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.value = .promptAstValue(v)
        }
      }()
      case 17: try {
        var v: Double?
        try decoder.decodeSingularDoubleField(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .jsNumberValue(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try { if let v = self._valueType {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
    } }()
    switch self.value {
    case .stringValue?: try {
      guard case .stringValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 2)
    }()
    case .intValue?: try {
      guard case .intValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularInt64Field(value: v, fieldNumber: 3)
    }()
    case .floatValue?: try {
      guard case .floatValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularDoubleField(value: v, fieldNumber: 4)
    }()
    case .boolValue?: try {
      guard case .boolValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularBoolField(value: v, fieldNumber: 5)
    }()
    case .listValue?: try {
      guard case .listValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 6)
    }()
    case .mapValue?: try {
      guard case .mapValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 7)
    }()
    case .classValue?: try {
      guard case .classValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 8)
    }()
    case .enumValue?: try {
      guard case .enumValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 9)
    }()
    case .handle?: try {
      guard case .handle(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 10)
    }()
    case .uint8ArrayValue?: try {
      guard case .uint8ArrayValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularBytesField(value: v, fieldNumber: 11)
    }()
    case .bigintValue?: try {
      guard case .bigintValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 12)
    }()
    case .tyValue?: try {
      guard case .tyValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 13)
    }()
    case .mediaValue?: try {
      guard case .mediaValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 15)
    }()
    case .promptAstValue?: try {
      guard case .promptAstValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 16)
    }()
    case .jsNumberValue?: try {
      guard case .jsNumberValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularDoubleField(value: v, fieldNumber: 17)
    }()
    case nil: break
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_InboundValue, rhs: BamlBridge_Cffi_V1_InboundValue) -> Bool {
    if lhs._valueType != rhs._valueType {return false}
    if lhs.value != rhs.value {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_InboundListValue: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".InboundListValue"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}values\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeRepeatedMessageField(value: &self.values) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.values.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.values, fieldNumber: 1)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_InboundListValue, rhs: BamlBridge_Cffi_V1_InboundListValue) -> Bool {
    if lhs.values != rhs.values {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_InboundMapValue: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".InboundMapValue"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}entries\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeRepeatedMessageField(value: &self.entries) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.entries.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.entries, fieldNumber: 1)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_InboundMapValue, rhs: BamlBridge_Cffi_V1_InboundMapValue) -> Bool {
    if lhs.entries != rhs.entries {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_InboundMapEntry: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".InboundMapEntry"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{3}string_key\0\u{3}int_key\0\u{3}bool_key\0\u{4}\u{2}enum_key\0\u{1}value\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.key != nil {try decoder.handleConflictingOneOf()}
          self.key = .stringKey(v)
        }
      }()
      case 2: try {
        var v: Int64?
        try decoder.decodeSingularInt64Field(value: &v)
        if let v = v {
          if self.key != nil {try decoder.handleConflictingOneOf()}
          self.key = .intKey(v)
        }
      }()
      case 3: try {
        var v: Bool?
        try decoder.decodeSingularBoolField(value: &v)
        if let v = v {
          if self.key != nil {try decoder.handleConflictingOneOf()}
          self.key = .boolKey(v)
        }
      }()
      case 5: try {
        var v: BamlBridge_Cffi_V1_InboundEnumValue?
        var hadOneofValue = false
        if let current = self.key {
          hadOneofValue = true
          if case .enumKey(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.key = .enumKey(v)
        }
      }()
      case 6: try { try decoder.decodeSingularMessageField(value: &self._value) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    switch self.key {
    case .stringKey?: try {
      guard case .stringKey(let v)? = self.key else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 1)
    }()
    case .intKey?: try {
      guard case .intKey(let v)? = self.key else { preconditionFailure() }
      try visitor.visitSingularInt64Field(value: v, fieldNumber: 2)
    }()
    case .boolKey?: try {
      guard case .boolKey(let v)? = self.key else { preconditionFailure() }
      try visitor.visitSingularBoolField(value: v, fieldNumber: 3)
    }()
    case .enumKey?: try {
      guard case .enumKey(let v)? = self.key else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 5)
    }()
    case nil: break
    }
    try { if let v = self._value {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 6)
    } }()
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_InboundMapEntry, rhs: BamlBridge_Cffi_V1_InboundMapEntry) -> Bool {
    if lhs.key != rhs.key {return false}
    if lhs._value != rhs._value {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_InboundClassValue: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".InboundClassValue"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{2}\u{2}fields\0\u{c}\u{1}\u{1}")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 2: try { try decoder.decodeRepeatedMessageField(value: &self.fields) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.fields.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.fields, fieldNumber: 2)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_InboundClassValue, rhs: BamlBridge_Cffi_V1_InboundClassValue) -> Bool {
    if lhs.fields != rhs.fields {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_InboundEnumValue: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".InboundEnumValue"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}name\0\u{1}value\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularStringField(value: &self.name) }()
      case 2: try { try decoder.decodeSingularStringField(value: &self.value) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.name.isEmpty {
      try visitor.visitSingularStringField(value: self.name, fieldNumber: 1)
    }
    if !self.value.isEmpty {
      try visitor.visitSingularStringField(value: self.value, fieldNumber: 2)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_InboundEnumValue, rhs: BamlBridge_Cffi_V1_InboundEnumValue) -> Bool {
    if lhs.name != rhs.name {return false}
    if lhs.value != rhs.value {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyArg: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyArg"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{3}type_var\0\u{3}type_value\0\u{b}type_definition\0\u{c}\u{3}\u{1}")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularStringField(value: &self.typeVar) }()
      case 2: try { try decoder.decodeSingularMessageField(value: &self._typeValue) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.typeVar.isEmpty {
      try visitor.visitSingularStringField(value: self.typeVar, fieldNumber: 1)
    }
    try { if let v = self._typeValue {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
    } }()
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyArg, rhs: BamlBridge_Cffi_V1_BamlTyArg) -> Bool {
    if lhs.typeVar != rhs.typeVar {return false}
    if lhs._typeValue != rhs._typeValue {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_CallFunctionArgs: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".CallFunctionArgs"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}kwargs\0\u{3}call_id\0\u{3}type_args\0\u{3}function_name\0\u{3}function_handle\0\u{1}invocation\0")

  fileprivate class _StorageClass {
    var _kwargs: [BamlBridge_Cffi_V1_InboundMapEntry] = []
    var _callID: UInt64 = 0
    var _typeArgs: [BamlBridge_Cffi_V1_BamlTyArg] = []
    var _callTarget: BamlBridge_Cffi_V1_CallFunctionArgs.OneOf_CallTarget?
    var _invocation: BamlBridge_Cffi_V1_InvocationOptions? = nil

      static nonisolated(unsafe) let defaultInstance = _StorageClass()

    private init() {}

    init(copying source: _StorageClass) {
      _kwargs = source._kwargs
      _callID = source._callID
      _typeArgs = source._typeArgs
      _callTarget = source._callTarget
      _invocation = source._invocation
    }
  }

  fileprivate mutating func _uniqueStorage() -> _StorageClass {
    if !isKnownUniquelyReferenced(&_storage) {
      _storage = _StorageClass(copying: _storage)
    }
    return _storage
  }

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    _ = _uniqueStorage()
    try withExtendedLifetime(_storage) { (_storage: _StorageClass) in
      while let fieldNumber = try decoder.nextFieldNumber() {
        switch fieldNumber {
        case 1: try { try decoder.decodeRepeatedMessageField(value: &_storage._kwargs) }()
        case 2: try { try decoder.decodeSingularUInt64Field(value: &_storage._callID) }()
        case 3: try { try decoder.decodeRepeatedMessageField(value: &_storage._typeArgs) }()
        case 4: try {
          var v: String?
          try decoder.decodeSingularStringField(value: &v)
          if let v = v {
            if _storage._callTarget != nil {try decoder.handleConflictingOneOf()}
            _storage._callTarget = .functionName(v)
          }
        }()
        case 5: try {
          var v: UInt64?
          try decoder.decodeSingularUInt64Field(value: &v)
          if let v = v {
            if _storage._callTarget != nil {try decoder.handleConflictingOneOf()}
            _storage._callTarget = .functionHandle(v)
          }
        }()
        case 6: try { try decoder.decodeSingularMessageField(value: &_storage._invocation) }()
        default: break
        }
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try withExtendedLifetime(_storage) { (_storage: _StorageClass) in
      if !_storage._kwargs.isEmpty {
        try visitor.visitRepeatedMessageField(value: _storage._kwargs, fieldNumber: 1)
      }
      if _storage._callID != 0 {
        try visitor.visitSingularUInt64Field(value: _storage._callID, fieldNumber: 2)
      }
      if !_storage._typeArgs.isEmpty {
        try visitor.visitRepeatedMessageField(value: _storage._typeArgs, fieldNumber: 3)
      }
      switch _storage._callTarget {
      case .functionName?: try {
        guard case .functionName(let v)? = _storage._callTarget else { preconditionFailure() }
        try visitor.visitSingularStringField(value: v, fieldNumber: 4)
      }()
      case .functionHandle?: try {
        guard case .functionHandle(let v)? = _storage._callTarget else { preconditionFailure() }
        try visitor.visitSingularUInt64Field(value: v, fieldNumber: 5)
      }()
      case nil: break
      }
      try { if let v = _storage._invocation {
        try visitor.visitSingularMessageField(value: v, fieldNumber: 6)
      } }()
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_CallFunctionArgs, rhs: BamlBridge_Cffi_V1_CallFunctionArgs) -> Bool {
    if lhs._storage !== rhs._storage {
      let storagesAreEqual: Bool = withExtendedLifetime((lhs._storage, rhs._storage)) { (_args: (_StorageClass, _StorageClass)) in
        let _storage = _args.0
        let rhs_storage = _args.1
        if _storage._kwargs != rhs_storage._kwargs {return false}
        if _storage._callID != rhs_storage._callID {return false}
        if _storage._typeArgs != rhs_storage._typeArgs {return false}
        if _storage._callTarget != rhs_storage._callTarget {return false}
        if _storage._invocation != rhs_storage._invocation {return false}
        return true
      }
      if !storagesAreEqual {return false}
    }
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_InvocationOptions: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".InvocationOptions"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}trace\0\u{1}cancel\0\u{3}deadline_ns\0\u{3}inherited_state\0\u{3}host_environment\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularMessageField(value: &self._trace) }()
      case 2: try { try decoder.decodeSingularMessageField(value: &self._cancel) }()
      case 3: try { try decoder.decodeSingularUInt64Field(value: &self._deadlineNs) }()
      case 4: try { try decoder.decodeSingularUInt64Field(value: &self.inheritedState) }()
      case 5: try { try decoder.decodeSingularUInt64Field(value: &self.hostEnvironment) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try { if let v = self._trace {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
    } }()
    try { if let v = self._cancel {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
    } }()
    try { if let v = self._deadlineNs {
      try visitor.visitSingularUInt64Field(value: v, fieldNumber: 3)
    } }()
    if self.inheritedState != 0 {
      try visitor.visitSingularUInt64Field(value: self.inheritedState, fieldNumber: 4)
    }
    if self.hostEnvironment != 0 {
      try visitor.visitSingularUInt64Field(value: self.hostEnvironment, fieldNumber: 5)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_InvocationOptions, rhs: BamlBridge_Cffi_V1_InvocationOptions) -> Bool {
    if lhs._trace != rhs._trace {return false}
    if lhs._cancel != rhs._cancel {return false}
    if lhs._deadlineNs != rhs._deadlineNs {return false}
    if lhs.inheritedState != rhs.inheritedState {return false}
    if lhs.hostEnvironment != rhs.hostEnvironment {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_TraceSelection: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".TraceSelection"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}options\0\u{1}reservation\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try {
        var v: BamlBridge_Cffi_V1_TraceOptions?
        var hadOneofValue = false
        if let current = self.selection {
          hadOneofValue = true
          if case .options(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.selection = .options(v)
        }
      }()
      case 2: try {
        var v: UInt64?
        try decoder.decodeSingularUInt64Field(value: &v)
        if let v = v {
          if self.selection != nil {try decoder.handleConflictingOneOf()}
          self.selection = .reservation(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    switch self.selection {
    case .options?: try {
      guard case .options(let v)? = self.selection else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
    }()
    case .reservation?: try {
      guard case .reservation(let v)? = self.selection else { preconditionFailure() }
      try visitor.visitSingularUInt64Field(value: v, fieldNumber: 2)
    }()
    case nil: break
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_TraceSelection, rhs: BamlBridge_Cffi_V1_TraceSelection) -> Bool {
    if lhs.selection != rhs.selection {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_TraceOptions: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".TraceOptions"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}mode\0\u{1}inputs\0\u{1}output\0\u{1}error\0\u{3}distinct_id\0\u{1}metadata\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularEnumField(value: &self._mode) }()
      case 2: try { try decoder.decodeSingularBoolField(value: &self._inputs) }()
      case 3: try { try decoder.decodeSingularBoolField(value: &self._output) }()
      case 4: try { try decoder.decodeSingularBoolField(value: &self._error) }()
      case 5: try { try decoder.decodeSingularStringField(value: &self._distinctID) }()
      case 6: try { try decoder.decodeMapField(fieldType: SwiftProtobuf._ProtobufMessageMap<SwiftProtobuf.ProtobufString,BamlBridge_Cffi_V1_TraceMetadataValue>.self, value: &self.metadata) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try { if let v = self._mode {
      try visitor.visitSingularEnumField(value: v, fieldNumber: 1)
    } }()
    try { if let v = self._inputs {
      try visitor.visitSingularBoolField(value: v, fieldNumber: 2)
    } }()
    try { if let v = self._output {
      try visitor.visitSingularBoolField(value: v, fieldNumber: 3)
    } }()
    try { if let v = self._error {
      try visitor.visitSingularBoolField(value: v, fieldNumber: 4)
    } }()
    try { if let v = self._distinctID {
      try visitor.visitSingularStringField(value: v, fieldNumber: 5)
    } }()
    if !self.metadata.isEmpty {
      try visitor.visitMapField(fieldType: SwiftProtobuf._ProtobufMessageMap<SwiftProtobuf.ProtobufString,BamlBridge_Cffi_V1_TraceMetadataValue>.self, value: self.metadata, fieldNumber: 6)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_TraceOptions, rhs: BamlBridge_Cffi_V1_TraceOptions) -> Bool {
    if lhs._mode != rhs._mode {return false}
    if lhs._inputs != rhs._inputs {return false}
    if lhs._output != rhs._output {return false}
    if lhs._error != rhs._error {return false}
    if lhs._distinctID != rhs._distinctID {return false}
    if lhs.metadata != rhs.metadata {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_TraceMetadataValue: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".TraceMetadataValue"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{3}string_value\0\u{3}int_value\0\u{3}float_value\0\u{3}bool_value\0\u{1}remove\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .stringValue(v)
        }
      }()
      case 2: try {
        var v: Int64?
        try decoder.decodeSingularSInt64Field(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .intValue(v)
        }
      }()
      case 3: try {
        var v: Double?
        try decoder.decodeSingularDoubleField(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .floatValue(v)
        }
      }()
      case 4: try {
        var v: Bool?
        try decoder.decodeSingularBoolField(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .boolValue(v)
        }
      }()
      case 5: try {
        var v: Bool?
        try decoder.decodeSingularBoolField(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .remove(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    switch self.value {
    case .stringValue?: try {
      guard case .stringValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 1)
    }()
    case .intValue?: try {
      guard case .intValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularSInt64Field(value: v, fieldNumber: 2)
    }()
    case .floatValue?: try {
      guard case .floatValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularDoubleField(value: v, fieldNumber: 3)
    }()
    case .boolValue?: try {
      guard case .boolValue(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularBoolField(value: v, fieldNumber: 4)
    }()
    case .remove?: try {
      guard case .remove(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularBoolField(value: v, fieldNumber: 5)
    }()
    case nil: break
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_TraceMetadataValue, rhs: BamlBridge_Cffi_V1_TraceMetadataValue) -> Bool {
    if lhs.value != rhs.value {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_CallAck: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".CallAck"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}error\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.response != nil {try decoder.handleConflictingOneOf()}
          self.response = .error(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try { if case .error(let v)? = self.response {
      try visitor.visitSingularStringField(value: v, fieldNumber: 1)
    } }()
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_CallAck, rhs: BamlBridge_Cffi_V1_CallAck) -> Bool {
    if lhs.response != rhs.response {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_HostCallCompletion: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".HostCallCompletion"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}returned\0\u{1}thrown\0\u{1}raised\0\u{3}contract_violation\0\u{3}bridge_failure\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try {
        var v: BamlBridge_Cffi_V1_InboundValue?
        var hadOneofValue = false
        if let current = self.outcome {
          hadOneofValue = true
          if case .returned(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.outcome = .returned(v)
        }
      }()
      case 2: try {
        var v: BamlBridge_Cffi_V1_InboundValue?
        var hadOneofValue = false
        if let current = self.outcome {
          hadOneofValue = true
          if case .thrown(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.outcome = .thrown(v)
        }
      }()
      case 3: try {
        var v: BamlBridge_Cffi_V1_HostException?
        var hadOneofValue = false
        if let current = self.outcome {
          hadOneofValue = true
          if case .raised(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.outcome = .raised(v)
        }
      }()
      case 4: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.outcome != nil {try decoder.handleConflictingOneOf()}
          self.outcome = .contractViolation(v)
        }
      }()
      case 5: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.outcome != nil {try decoder.handleConflictingOneOf()}
          self.outcome = .bridgeFailure(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    switch self.outcome {
    case .returned?: try {
      guard case .returned(let v)? = self.outcome else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
    }()
    case .thrown?: try {
      guard case .thrown(let v)? = self.outcome else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
    }()
    case .raised?: try {
      guard case .raised(let v)? = self.outcome else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 3)
    }()
    case .contractViolation?: try {
      guard case .contractViolation(let v)? = self.outcome else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 4)
    }()
    case .bridgeFailure?: try {
      guard case .bridgeFailure(let v)? = self.outcome else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 5)
    }()
    case nil: break
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_HostCallCompletion, rhs: BamlBridge_Cffi_V1_HostCallCompletion) -> Bool {
    if lhs.outcome != rhs.outcome {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_HostException: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".HostException"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}message\0\u{3}class_name\0\u{1}language\0\u{1}traceback\0\u{1}handle\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularStringField(value: &self.message) }()
      case 2: try { try decoder.decodeSingularStringField(value: &self.className) }()
      case 3: try { try decoder.decodeSingularStringField(value: &self.language) }()
      case 4: try { try decoder.decodeSingularStringField(value: &self._traceback) }()
      case 5: try { try decoder.decodeSingularUInt64Field(value: &self.handle) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.message.isEmpty {
      try visitor.visitSingularStringField(value: self.message, fieldNumber: 1)
    }
    if !self.className.isEmpty {
      try visitor.visitSingularStringField(value: self.className, fieldNumber: 2)
    }
    if !self.language.isEmpty {
      try visitor.visitSingularStringField(value: self.language, fieldNumber: 3)
    }
    try { if let v = self._traceback {
      try visitor.visitSingularStringField(value: v, fieldNumber: 4)
    } }()
    if self.handle != 0 {
      try visitor.visitSingularUInt64Field(value: self.handle, fieldNumber: 5)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_HostException, rhs: BamlBridge_Cffi_V1_HostException) -> Bool {
    if lhs.message != rhs.message {return false}
    if lhs.className != rhs.className {return false}
    if lhs.language != rhs.language {return false}
    if lhs._traceback != rhs._traceback {return false}
    if lhs.handle != rhs.handle {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}
