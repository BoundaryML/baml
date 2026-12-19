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

nonisolated enum BamlBridge_Cffi_V1_MediaTypeEnum: SwiftProtobuf.Enum, Swift.CaseIterable {
  typealias RawValue = Int
  case mediaTypeUnspecified
  case image
  case audio
  case pdf
  case video
  case UNRECOGNIZED(Int)

  init() {
    self = .mediaTypeUnspecified
  }

  init?(rawValue: Int) {
    switch rawValue {
    case 0: self = .mediaTypeUnspecified
    case 1: self = .image
    case 2: self = .audio
    case 3: self = .pdf
    case 4: self = .video
    default: self = .UNRECOGNIZED(rawValue)
    }
  }

  var rawValue: Int {
    switch self {
    case .mediaTypeUnspecified: return 0
    case .image: return 1
    case .audio: return 2
    case .pdf: return 3
    case .video: return 4
    case .UNRECOGNIZED(let i): return i
    }
  }

  static let allCases: [BamlBridge_Cffi_V1_MediaTypeEnum] = [
    .mediaTypeUnspecified,
    .image,
    .audio,
    .pdf,
    .video,
  ]

}

nonisolated struct BamlBridge_Cffi_V1_BamlOutboundResult: Sendable {

  var result: BamlBridge_Cffi_V1_BamlOutboundResult.OneOf_Result? = nil

  var ok: BamlBridge_Cffi_V1_BamlOutboundValue {
    get {
      if case .ok(let v)? = result {return v}
      return BamlBridge_Cffi_V1_BamlOutboundValue()
    }
    set {result = .ok(newValue)}
  }

  var error: BamlBridge_Cffi_V1_BamlOutboundError {
    get {
      if case .error(let v)? = result {return v}
      return BamlBridge_Cffi_V1_BamlOutboundError()
    }
    set {result = .error(newValue)}
  }

  var panic: BamlBridge_Cffi_V1_BamlOutboundPanic {
    get {
      if case .panic(let v)? = result {return v}
      return BamlBridge_Cffi_V1_BamlOutboundPanic()
    }
    set {result = .panic(newValue)}
  }

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Result: Equatable, Sendable {
    case ok(BamlBridge_Cffi_V1_BamlOutboundValue)
    case error(BamlBridge_Cffi_V1_BamlOutboundError)
    case panic(BamlBridge_Cffi_V1_BamlOutboundPanic)

  }

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlOutboundError: Sendable {

  var value: BamlBridge_Cffi_V1_BamlOutboundValue {
    get {_value ?? BamlBridge_Cffi_V1_BamlOutboundValue()}
    set {_value = newValue}
  }
  var hasValue: Bool {self._value != nil}
  mutating func clearValue() {self._value = nil}

  var trace: [String] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _value: BamlBridge_Cffi_V1_BamlOutboundValue? = nil
}

nonisolated struct BamlBridge_Cffi_V1_BamlOutboundPanic: Sendable {

  var value: BamlBridge_Cffi_V1_BamlOutboundValue {
    get {_value ?? BamlBridge_Cffi_V1_BamlOutboundValue()}
    set {_value = newValue}
  }
  var hasValue: Bool {self._value != nil}
  mutating func clearValue() {self._value = nil}

  var trace: [String] = []

  var isExitPanic: Bool = false

  var exitCode: Int64 = 0

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _value: BamlBridge_Cffi_V1_BamlOutboundValue? = nil
}

nonisolated struct BamlBridge_Cffi_V1_BamlOutboundValue: @unchecked Sendable {

  var value: OneOf_Value? {
    get {return _storage._value}
    set {_uniqueStorage()._value = newValue}
  }

  var nullValue: BamlBridge_Cffi_V1_BamlValueNull {
    get {
      if case .nullValue(let v)? = _storage._value {return v}
      return BamlBridge_Cffi_V1_BamlValueNull()
    }
    set {_uniqueStorage()._value = .nullValue(newValue)}
  }

  var stringValue: String {
    get {
      if case .stringValue(let v)? = _storage._value {return v}
      return String()
    }
    set {_uniqueStorage()._value = .stringValue(newValue)}
  }

  var intValue: Int64 {
    get {
      if case .intValue(let v)? = _storage._value {return v}
      return 0
    }
    set {_uniqueStorage()._value = .intValue(newValue)}
  }

  var floatValue: Double {
    get {
      if case .floatValue(let v)? = _storage._value {return v}
      return 0
    }
    set {_uniqueStorage()._value = .floatValue(newValue)}
  }

  var boolValue: Bool {
    get {
      if case .boolValue(let v)? = _storage._value {return v}
      return false
    }
    set {_uniqueStorage()._value = .boolValue(newValue)}
  }

  var classValue: BamlBridge_Cffi_V1_BamlValueClass {
    get {
      if case .classValue(let v)? = _storage._value {return v}
      return BamlBridge_Cffi_V1_BamlValueClass()
    }
    set {_uniqueStorage()._value = .classValue(newValue)}
  }

  var enumValue: BamlBridge_Cffi_V1_BamlValueEnum {
    get {
      if case .enumValue(let v)? = _storage._value {return v}
      return BamlBridge_Cffi_V1_BamlValueEnum()
    }
    set {_uniqueStorage()._value = .enumValue(newValue)}
  }

  var literalValue: BamlBridge_Cffi_V1_BamlLiteralValue {
    get {
      if case .literalValue(let v)? = _storage._value {return v}
      return BamlBridge_Cffi_V1_BamlLiteralValue()
    }
    set {_uniqueStorage()._value = .literalValue(newValue)}
  }

  var listValue: BamlBridge_Cffi_V1_BamlValueList {
    get {
      if case .listValue(let v)? = _storage._value {return v}
      return BamlBridge_Cffi_V1_BamlValueList()
    }
    set {_uniqueStorage()._value = .listValue(newValue)}
  }

  var mapValue: BamlBridge_Cffi_V1_BamlValueMap {
    get {
      if case .mapValue(let v)? = _storage._value {return v}
      return BamlBridge_Cffi_V1_BamlValueMap()
    }
    set {_uniqueStorage()._value = .mapValue(newValue)}
  }

  var unionVariantValue: BamlBridge_Cffi_V1_BamlValueUnionVariant {
    get {
      if case .unionVariantValue(let v)? = _storage._value {return v}
      return BamlBridge_Cffi_V1_BamlValueUnionVariant()
    }
    set {_uniqueStorage()._value = .unionVariantValue(newValue)}
  }

  var handleValue: BamlBridge_Cffi_V1_BamlOutboundHandle {
    get {
      if case .handleValue(let v)? = _storage._value {return v}
      return BamlBridge_Cffi_V1_BamlOutboundHandle()
    }
    set {_uniqueStorage()._value = .handleValue(newValue)}
  }

  var mediaValue: BamlBridge_Cffi_V1_BamlValueMedia {
    get {
      if case .mediaValue(let v)? = _storage._value {return v}
      return BamlBridge_Cffi_V1_BamlValueMedia()
    }
    set {_uniqueStorage()._value = .mediaValue(newValue)}
  }

  var promptAstValue: BamlBridge_Cffi_V1_BamlValuePromptAst {
    get {
      if case .promptAstValue(let v)? = _storage._value {return v}
      return BamlBridge_Cffi_V1_BamlValuePromptAst()
    }
    set {_uniqueStorage()._value = .promptAstValue(newValue)}
  }

  var uint8ArrayValue: Data {
    get {
      if case .uint8ArrayValue(let v)? = _storage._value {return v}
      return Data()
    }
    set {_uniqueStorage()._value = .uint8ArrayValue(newValue)}
  }

  var bigintValue: String {
    get {
      if case .bigintValue(let v)? = _storage._value {return v}
      return String()
    }
    set {_uniqueStorage()._value = .bigintValue(newValue)}
  }

  var tyValue: BamlBridge_Cffi_V1_BamlTy {
    get {
      if case .tyValue(let v)? = _storage._value {return v}
      return BamlBridge_Cffi_V1_BamlTy()
    }
    set {_uniqueStorage()._value = .tyValue(newValue)}
  }

  var tupleValue: BamlBridge_Cffi_V1_BamlValueTuple {
    get {
      if case .tupleValue(let v)? = _storage._value {return v}
      return BamlBridge_Cffi_V1_BamlValueTuple()
    }
    set {_uniqueStorage()._value = .tupleValue(newValue)}
  }

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Value: Equatable, Sendable {
    case nullValue(BamlBridge_Cffi_V1_BamlValueNull)
    case stringValue(String)
    case intValue(Int64)
    case floatValue(Double)
    case boolValue(Bool)
    case classValue(BamlBridge_Cffi_V1_BamlValueClass)
    case enumValue(BamlBridge_Cffi_V1_BamlValueEnum)
    case literalValue(BamlBridge_Cffi_V1_BamlLiteralValue)
    case listValue(BamlBridge_Cffi_V1_BamlValueList)
    case mapValue(BamlBridge_Cffi_V1_BamlValueMap)
    case unionVariantValue(BamlBridge_Cffi_V1_BamlValueUnionVariant)
    case handleValue(BamlBridge_Cffi_V1_BamlOutboundHandle)
    case mediaValue(BamlBridge_Cffi_V1_BamlValueMedia)
    case promptAstValue(BamlBridge_Cffi_V1_BamlValuePromptAst)
    case uint8ArrayValue(Data)
    case bigintValue(String)
    case tyValue(BamlBridge_Cffi_V1_BamlTy)
    case tupleValue(BamlBridge_Cffi_V1_BamlValueTuple)

  }

  init() {}

  fileprivate var _storage = _StorageClass.defaultInstance
}

nonisolated struct BamlBridge_Cffi_V1_BamlOutboundHandle: Sendable {

  var key: UInt64 = 0

  var handleType: BamlBridge_Cffi_V1_BamlHandleType = .handleUnspecified

  var ty: BamlBridge_Cffi_V1_BamlTy {
    get {_ty ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_ty = newValue}
  }
  var hasTy: Bool {self._ty != nil}
  mutating func clearTy() {self._ty = nil}

  var pin: UInt64 = 0

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _ty: BamlBridge_Cffi_V1_BamlTy? = nil
}

nonisolated struct BamlBridge_Cffi_V1_BamlValueNull: Sendable {

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlValueList: Sendable {

  var itemType: BamlBridge_Cffi_V1_BamlTy {
    get {_itemType ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_itemType = newValue}
  }
  var hasItemType: Bool {self._itemType != nil}
  mutating func clearItemType() {self._itemType = nil}

  var items: [BamlBridge_Cffi_V1_BamlOutboundValue] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _itemType: BamlBridge_Cffi_V1_BamlTy? = nil
}

nonisolated struct BamlBridge_Cffi_V1_BamlValueTuple: Sendable {

  var items: [BamlBridge_Cffi_V1_BamlOutboundValue] = []

  var tupleType: BamlBridge_Cffi_V1_BamlTy {
    get {_tupleType ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_tupleType = newValue}
  }
  var hasTupleType: Bool {self._tupleType != nil}
  mutating func clearTupleType() {self._tupleType = nil}

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _tupleType: BamlBridge_Cffi_V1_BamlTy? = nil
}

nonisolated struct BamlBridge_Cffi_V1_BamlOutboundMapEntry: Sendable {

  var key: String = String()

  var value: BamlBridge_Cffi_V1_BamlOutboundValue {
    get {_value ?? BamlBridge_Cffi_V1_BamlOutboundValue()}
    set {_value = newValue}
  }
  var hasValue: Bool {self._value != nil}
  mutating func clearValue() {self._value = nil}

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _value: BamlBridge_Cffi_V1_BamlOutboundValue? = nil
}

nonisolated struct BamlBridge_Cffi_V1_BamlValueMap: Sendable {

  var keyType: BamlBridge_Cffi_V1_BamlTy {
    get {_keyType ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_keyType = newValue}
  }
  var hasKeyType: Bool {self._keyType != nil}
  mutating func clearKeyType() {self._keyType = nil}

  var valueType: BamlBridge_Cffi_V1_BamlTy {
    get {_valueType ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_valueType = newValue}
  }
  var hasValueType: Bool {self._valueType != nil}
  mutating func clearValueType() {self._valueType = nil}

  var entries: [BamlBridge_Cffi_V1_BamlOutboundMapEntry] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _keyType: BamlBridge_Cffi_V1_BamlTy? = nil
  fileprivate var _valueType: BamlBridge_Cffi_V1_BamlTy? = nil
}

nonisolated struct BamlBridge_Cffi_V1_BamlValueClass: Sendable {

  var name: String = String()

  var fields: [BamlBridge_Cffi_V1_BamlOutboundMapEntry] = []

  var typeArgs: [BamlBridge_Cffi_V1_BamlTy] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlValueEnum: Sendable {

  var name: String = String()

  var value: String = String()

  var isDynamic: Bool = false

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlValueUnionVariant: @unchecked Sendable {

  var name: String {
    get {_storage._name}
    set {_uniqueStorage()._name = newValue}
  }

  var isOptional: Bool {
    get {_storage._isOptional}
    set {_uniqueStorage()._isOptional = newValue}
  }

  var isSinglePattern: Bool {
    get {_storage._isSinglePattern}
    set {_uniqueStorage()._isSinglePattern = newValue}
  }

  var selfType: BamlBridge_Cffi_V1_BamlTy {
    get {_storage._selfType ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_uniqueStorage()._selfType = newValue}
  }
  var hasSelfType: Bool {_storage._selfType != nil}
  mutating func clearSelfType() {_uniqueStorage()._selfType = nil}

  var valueOptionName: String {
    get {_storage._valueOptionName}
    set {_uniqueStorage()._valueOptionName = newValue}
  }

  var value: BamlBridge_Cffi_V1_BamlOutboundValue {
    get {_storage._value ?? BamlBridge_Cffi_V1_BamlOutboundValue()}
    set {_uniqueStorage()._value = newValue}
  }
  var hasValue: Bool {_storage._value != nil}
  mutating func clearValue() {_uniqueStorage()._value = nil}

  var selectedOptionIndex: UInt32 {
    get {_storage._selectedOptionIndex ?? 0}
    set {_uniqueStorage()._selectedOptionIndex = newValue}
  }
  var hasSelectedOptionIndex: Bool {_storage._selectedOptionIndex != nil}
  mutating func clearSelectedOptionIndex() {_uniqueStorage()._selectedOptionIndex = nil}

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _storage = _StorageClass.defaultInstance
}

nonisolated struct BamlBridge_Cffi_V1_BamlValueMedia: Sendable {

  var media: BamlBridge_Cffi_V1_MediaTypeEnum = .mediaTypeUnspecified

  var mimeType: String {
    get {_mimeType ?? String()}
    set {_mimeType = newValue}
  }
  var hasMimeType: Bool {self._mimeType != nil}
  mutating func clearMimeType() {self._mimeType = nil}

  var value: BamlBridge_Cffi_V1_BamlValueMedia.OneOf_Value? = nil

  var url: String {
    get {
      if case .url(let v)? = value {return v}
      return String()
    }
    set {value = .url(newValue)}
  }

  var base64: String {
    get {
      if case .base64(let v)? = value {return v}
      return String()
    }
    set {value = .base64(newValue)}
  }

  var fileContent: BamlBridge_Cffi_V1_BamlValueMediaFileContent {
    get {
      if case .fileContent(let v)? = value {return v}
      return BamlBridge_Cffi_V1_BamlValueMediaFileContent()
    }
    set {value = .fileContent(newValue)}
  }

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Value: Equatable, Sendable {
    case url(String)
    case base64(String)
    case fileContent(BamlBridge_Cffi_V1_BamlValueMediaFileContent)

  }

  init() {}

  fileprivate var _mimeType: String? = nil
}

nonisolated struct BamlBridge_Cffi_V1_BamlValueMediaFileContent: Sendable {

  var name: String = String()

  var base64: String = String()

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlValuePromptAst: Sendable {

  var value: BamlBridge_Cffi_V1_BamlValuePromptAst.OneOf_Value? = nil

  var simple: BamlBridge_Cffi_V1_BamlValuePromptAstSimple {
    get {
      if case .simple(let v)? = value {return v}
      return BamlBridge_Cffi_V1_BamlValuePromptAstSimple()
    }
    set {value = .simple(newValue)}
  }

  var message: BamlBridge_Cffi_V1_BamlValuePromptAstMessage {
    get {
      if case .message(let v)? = value {return v}
      return BamlBridge_Cffi_V1_BamlValuePromptAstMessage()
    }
    set {value = .message(newValue)}
  }

  var multiple: BamlBridge_Cffi_V1_BamlValuePromptAstMultiple {
    get {
      if case .multiple(let v)? = value {return v}
      return BamlBridge_Cffi_V1_BamlValuePromptAstMultiple()
    }
    set {value = .multiple(newValue)}
  }

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Value: Equatable, Sendable {
    case simple(BamlBridge_Cffi_V1_BamlValuePromptAstSimple)
    case message(BamlBridge_Cffi_V1_BamlValuePromptAstMessage)
    case multiple(BamlBridge_Cffi_V1_BamlValuePromptAstMultiple)

  }

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlValuePromptAstMessage: Sendable {

  var role: String = String()

  var content: BamlBridge_Cffi_V1_BamlValuePromptAstSimple {
    get {_content ?? BamlBridge_Cffi_V1_BamlValuePromptAstSimple()}
    set {_content = newValue}
  }
  var hasContent: Bool {self._content != nil}
  mutating func clearContent() {self._content = nil}

  var metadataAsJson: String = String()

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _content: BamlBridge_Cffi_V1_BamlValuePromptAstSimple? = nil
}

nonisolated struct BamlBridge_Cffi_V1_BamlValuePromptAstMultiple: Sendable {

  var items: [BamlBridge_Cffi_V1_BamlValuePromptAst] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlValuePromptAstSimple: Sendable {

  var value: BamlBridge_Cffi_V1_BamlValuePromptAstSimple.OneOf_Value? = nil

  var string: String {
    get {
      if case .string(let v)? = value {return v}
      return String()
    }
    set {value = .string(newValue)}
  }

  var media: BamlBridge_Cffi_V1_BamlValueMedia {
    get {
      if case .media(let v)? = value {return v}
      return BamlBridge_Cffi_V1_BamlValueMedia()
    }
    set {value = .media(newValue)}
  }

  var multiple: BamlBridge_Cffi_V1_BamlValuePromptAstSimpleMultiple {
    get {
      if case .multiple(let v)? = value {return v}
      return BamlBridge_Cffi_V1_BamlValuePromptAstSimpleMultiple()
    }
    set {value = .multiple(newValue)}
  }

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Value: Equatable, Sendable {
    case string(String)
    case media(BamlBridge_Cffi_V1_BamlValueMedia)
    case multiple(BamlBridge_Cffi_V1_BamlValuePromptAstSimpleMultiple)

  }

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlValuePromptAstSimpleMultiple: Sendable {

  var items: [BamlBridge_Cffi_V1_BamlValuePromptAstSimple] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlToHostCall: Sendable {

  var args: [BamlBridge_Cffi_V1_BamlToHostArg] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_HostInvocation: Sendable {

  var hostValueKey: UInt64 = 0

  var callbackID: UInt32 = 0

  var applicationArgs: Data = Data()

  var effectiveState: UInt64 = 0

  var hostEnvironment: UInt64 = 0

  var cancel: BamlBridge_Cffi_V1_BamlOutboundValue {
    get {_cancel ?? BamlBridge_Cffi_V1_BamlOutboundValue()}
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

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _cancel: BamlBridge_Cffi_V1_BamlOutboundValue? = nil
  fileprivate var _deadlineNs: UInt64? = nil
}

nonisolated struct BamlBridge_Cffi_V1_BamlToHostArg: Sendable {

  var value: BamlBridge_Cffi_V1_BamlOutboundValue {
    get {_value ?? BamlBridge_Cffi_V1_BamlOutboundValue()}
    set {_value = newValue}
  }
  var hasValue: Bool {self._value != nil}
  mutating func clearValue() {self._value = nil}

  var argName: String = String()

  var isOptionalArg: Bool = false

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _value: BamlBridge_Cffi_V1_BamlOutboundValue? = nil
}

nonisolated struct BamlBridge_Cffi_V1_BamlLiteralValue: Sendable {

  var literal: BamlBridge_Cffi_V1_BamlLiteralValue.OneOf_Literal? = nil

  var stringValue: String {
    get {
      if case .stringValue(let v)? = literal {return v}
      return String()
    }
    set {literal = .stringValue(newValue)}
  }

  var intValue: Int64 {
    get {
      if case .intValue(let v)? = literal {return v}
      return 0
    }
    set {literal = .intValue(newValue)}
  }

  var boolValue: Bool {
    get {
      if case .boolValue(let v)? = literal {return v}
      return false
    }
    set {literal = .boolValue(newValue)}
  }

  var bigintValue: String {
    get {
      if case .bigintValue(let v)? = literal {return v}
      return String()
    }
    set {literal = .bigintValue(newValue)}
  }

  var floatValue: String {
    get {
      if case .floatValue(let v)? = literal {return v}
      return String()
    }
    set {literal = .floatValue(newValue)}
  }

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Literal: Equatable, Sendable {
    case stringValue(String)
    case intValue(Int64)
    case boolValue(Bool)
    case bigintValue(String)
    case floatValue(String)

  }

  init() {}
}

fileprivate nonisolated let _protobuf_package = "baml_bridge.cffi.v1"

nonisolated extension BamlBridge_Cffi_V1_MediaTypeEnum: SwiftProtobuf._ProtoNameProviding {
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{2}\0MEDIA_TYPE_UNSPECIFIED\0\u{1}IMAGE\0\u{1}AUDIO\0\u{1}PDF\0\u{1}VIDEO\0")
}

nonisolated extension BamlBridge_Cffi_V1_BamlOutboundResult: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlOutboundResult"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}ok\0\u{1}error\0\u{1}panic\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try {
        var v: BamlBridge_Cffi_V1_BamlOutboundValue?
        var hadOneofValue = false
        if let current = self.result {
          hadOneofValue = true
          if case .ok(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.result = .ok(v)
        }
      }()
      case 2: try {
        var v: BamlBridge_Cffi_V1_BamlOutboundError?
        var hadOneofValue = false
        if let current = self.result {
          hadOneofValue = true
          if case .error(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.result = .error(v)
        }
      }()
      case 3: try {
        var v: BamlBridge_Cffi_V1_BamlOutboundPanic?
        var hadOneofValue = false
        if let current = self.result {
          hadOneofValue = true
          if case .panic(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.result = .panic(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    switch self.result {
    case .ok?: try {
      guard case .ok(let v)? = self.result else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
    }()
    case .error?: try {
      guard case .error(let v)? = self.result else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
    }()
    case .panic?: try {
      guard case .panic(let v)? = self.result else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 3)
    }()
    case nil: break
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlOutboundResult, rhs: BamlBridge_Cffi_V1_BamlOutboundResult) -> Bool {
    if lhs.result != rhs.result {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlOutboundError: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlOutboundError"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}value\0\u{1}trace\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularMessageField(value: &self._value) }()
      case 2: try { try decoder.decodeRepeatedStringField(value: &self.trace) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try { if let v = self._value {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
    } }()
    if !self.trace.isEmpty {
      try visitor.visitRepeatedStringField(value: self.trace, fieldNumber: 2)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlOutboundError, rhs: BamlBridge_Cffi_V1_BamlOutboundError) -> Bool {
    if lhs._value != rhs._value {return false}
    if lhs.trace != rhs.trace {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlOutboundPanic: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlOutboundPanic"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}value\0\u{1}trace\0\u{3}is_exit_panic\0\u{3}exit_code\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularMessageField(value: &self._value) }()
      case 2: try { try decoder.decodeRepeatedStringField(value: &self.trace) }()
      case 3: try { try decoder.decodeSingularBoolField(value: &self.isExitPanic) }()
      case 4: try { try decoder.decodeSingularInt64Field(value: &self.exitCode) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try { if let v = self._value {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
    } }()
    if !self.trace.isEmpty {
      try visitor.visitRepeatedStringField(value: self.trace, fieldNumber: 2)
    }
    if self.isExitPanic != false {
      try visitor.visitSingularBoolField(value: self.isExitPanic, fieldNumber: 3)
    }
    if self.exitCode != 0 {
      try visitor.visitSingularInt64Field(value: self.exitCode, fieldNumber: 4)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlOutboundPanic, rhs: BamlBridge_Cffi_V1_BamlOutboundPanic) -> Bool {
    if lhs._value != rhs._value {return false}
    if lhs.trace != rhs.trace {return false}
    if lhs.isExitPanic != rhs.isExitPanic {return false}
    if lhs.exitCode != rhs.exitCode {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlOutboundValue: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlOutboundValue"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{4}\u{2}null_value\0\u{3}string_value\0\u{3}int_value\0\u{3}float_value\0\u{3}bool_value\0\u{3}class_value\0\u{3}enum_value\0\u{3}literal_value\0\u{4}\u{2}list_value\0\u{3}map_value\0\u{3}union_variant_value\0\u{4}\u{3}handle_value\0\u{3}media_value\0\u{3}prompt_ast_value\0\u{3}uint8array_value\0\u{3}bigint_value\0\u{3}ty_value\0\u{4}\u{2}tuple_value\0\u{b}ty_def_value\0\u{c}\u{16}\u{1}")

  fileprivate class _StorageClass {
    var _value: BamlBridge_Cffi_V1_BamlOutboundValue.OneOf_Value?

      static nonisolated(unsafe) let defaultInstance = _StorageClass()

    private init() {}

    init(copying source: _StorageClass) {
      _value = source._value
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
        case 2: try {
          var v: BamlBridge_Cffi_V1_BamlValueNull?
          var hadOneofValue = false
          if let current = _storage._value {
            hadOneofValue = true
            if case .nullValue(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._value = .nullValue(v)
          }
        }()
        case 3: try {
          var v: String?
          try decoder.decodeSingularStringField(value: &v)
          if let v = v {
            if _storage._value != nil {try decoder.handleConflictingOneOf()}
            _storage._value = .stringValue(v)
          }
        }()
        case 4: try {
          var v: Int64?
          try decoder.decodeSingularInt64Field(value: &v)
          if let v = v {
            if _storage._value != nil {try decoder.handleConflictingOneOf()}
            _storage._value = .intValue(v)
          }
        }()
        case 5: try {
          var v: Double?
          try decoder.decodeSingularDoubleField(value: &v)
          if let v = v {
            if _storage._value != nil {try decoder.handleConflictingOneOf()}
            _storage._value = .floatValue(v)
          }
        }()
        case 6: try {
          var v: Bool?
          try decoder.decodeSingularBoolField(value: &v)
          if let v = v {
            if _storage._value != nil {try decoder.handleConflictingOneOf()}
            _storage._value = .boolValue(v)
          }
        }()
        case 7: try {
          var v: BamlBridge_Cffi_V1_BamlValueClass?
          var hadOneofValue = false
          if let current = _storage._value {
            hadOneofValue = true
            if case .classValue(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._value = .classValue(v)
          }
        }()
        case 8: try {
          var v: BamlBridge_Cffi_V1_BamlValueEnum?
          var hadOneofValue = false
          if let current = _storage._value {
            hadOneofValue = true
            if case .enumValue(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._value = .enumValue(v)
          }
        }()
        case 9: try {
          var v: BamlBridge_Cffi_V1_BamlLiteralValue?
          var hadOneofValue = false
          if let current = _storage._value {
            hadOneofValue = true
            if case .literalValue(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._value = .literalValue(v)
          }
        }()
        case 11: try {
          var v: BamlBridge_Cffi_V1_BamlValueList?
          var hadOneofValue = false
          if let current = _storage._value {
            hadOneofValue = true
            if case .listValue(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._value = .listValue(v)
          }
        }()
        case 12: try {
          var v: BamlBridge_Cffi_V1_BamlValueMap?
          var hadOneofValue = false
          if let current = _storage._value {
            hadOneofValue = true
            if case .mapValue(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._value = .mapValue(v)
          }
        }()
        case 13: try {
          var v: BamlBridge_Cffi_V1_BamlValueUnionVariant?
          var hadOneofValue = false
          if let current = _storage._value {
            hadOneofValue = true
            if case .unionVariantValue(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._value = .unionVariantValue(v)
          }
        }()
        case 16: try {
          var v: BamlBridge_Cffi_V1_BamlOutboundHandle?
          var hadOneofValue = false
          if let current = _storage._value {
            hadOneofValue = true
            if case .handleValue(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._value = .handleValue(v)
          }
        }()
        case 17: try {
          var v: BamlBridge_Cffi_V1_BamlValueMedia?
          var hadOneofValue = false
          if let current = _storage._value {
            hadOneofValue = true
            if case .mediaValue(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._value = .mediaValue(v)
          }
        }()
        case 18: try {
          var v: BamlBridge_Cffi_V1_BamlValuePromptAst?
          var hadOneofValue = false
          if let current = _storage._value {
            hadOneofValue = true
            if case .promptAstValue(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._value = .promptAstValue(v)
          }
        }()
        case 19: try {
          var v: Data?
          try decoder.decodeSingularBytesField(value: &v)
          if let v = v {
            if _storage._value != nil {try decoder.handleConflictingOneOf()}
            _storage._value = .uint8ArrayValue(v)
          }
        }()
        case 20: try {
          var v: String?
          try decoder.decodeSingularStringField(value: &v)
          if let v = v {
            if _storage._value != nil {try decoder.handleConflictingOneOf()}
            _storage._value = .bigintValue(v)
          }
        }()
        case 21: try {
          var v: BamlBridge_Cffi_V1_BamlTy?
          var hadOneofValue = false
          if let current = _storage._value {
            hadOneofValue = true
            if case .tyValue(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._value = .tyValue(v)
          }
        }()
        case 23: try {
          var v: BamlBridge_Cffi_V1_BamlValueTuple?
          var hadOneofValue = false
          if let current = _storage._value {
            hadOneofValue = true
            if case .tupleValue(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._value = .tupleValue(v)
          }
        }()
        default: break
        }
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try withExtendedLifetime(_storage) { (_storage: _StorageClass) in
      switch _storage._value {
      case .nullValue?: try {
        guard case .nullValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
      }()
      case .stringValue?: try {
        guard case .stringValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularStringField(value: v, fieldNumber: 3)
      }()
      case .intValue?: try {
        guard case .intValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularInt64Field(value: v, fieldNumber: 4)
      }()
      case .floatValue?: try {
        guard case .floatValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularDoubleField(value: v, fieldNumber: 5)
      }()
      case .boolValue?: try {
        guard case .boolValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularBoolField(value: v, fieldNumber: 6)
      }()
      case .classValue?: try {
        guard case .classValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 7)
      }()
      case .enumValue?: try {
        guard case .enumValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 8)
      }()
      case .literalValue?: try {
        guard case .literalValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 9)
      }()
      case .listValue?: try {
        guard case .listValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 11)
      }()
      case .mapValue?: try {
        guard case .mapValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 12)
      }()
      case .unionVariantValue?: try {
        guard case .unionVariantValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 13)
      }()
      case .handleValue?: try {
        guard case .handleValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 16)
      }()
      case .mediaValue?: try {
        guard case .mediaValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 17)
      }()
      case .promptAstValue?: try {
        guard case .promptAstValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 18)
      }()
      case .uint8ArrayValue?: try {
        guard case .uint8ArrayValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularBytesField(value: v, fieldNumber: 19)
      }()
      case .bigintValue?: try {
        guard case .bigintValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularStringField(value: v, fieldNumber: 20)
      }()
      case .tyValue?: try {
        guard case .tyValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 21)
      }()
      case .tupleValue?: try {
        guard case .tupleValue(let v)? = _storage._value else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 23)
      }()
      case nil: break
      }
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlOutboundValue, rhs: BamlBridge_Cffi_V1_BamlOutboundValue) -> Bool {
    if lhs._storage !== rhs._storage {
      let storagesAreEqual: Bool = withExtendedLifetime((lhs._storage, rhs._storage)) { (_args: (_StorageClass, _StorageClass)) in
        let _storage = _args.0
        let rhs_storage = _args.1
        if _storage._value != rhs_storage._value {return false}
        return true
      }
      if !storagesAreEqual {return false}
    }
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlOutboundHandle: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlOutboundHandle"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}key\0\u{3}handle_type\0\u{1}ty\0\u{1}pin\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularUInt64Field(value: &self.key) }()
      case 2: try { try decoder.decodeSingularEnumField(value: &self.handleType) }()
      case 3: try { try decoder.decodeSingularMessageField(value: &self._ty) }()
      case 4: try { try decoder.decodeSingularUInt64Field(value: &self.pin) }()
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
    try { if let v = self._ty {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 3)
    } }()
    if self.pin != 0 {
      try visitor.visitSingularUInt64Field(value: self.pin, fieldNumber: 4)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlOutboundHandle, rhs: BamlBridge_Cffi_V1_BamlOutboundHandle) -> Bool {
    if lhs.key != rhs.key {return false}
    if lhs.handleType != rhs.handleType {return false}
    if lhs._ty != rhs._ty {return false}
    if lhs.pin != rhs.pin {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlValueNull: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlValueNull"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap()

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while try decoder.nextFieldNumber() != nil {}
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlValueNull, rhs: BamlBridge_Cffi_V1_BamlValueNull) -> Bool {
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlValueList: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlValueList"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{3}item_type\0\u{1}items\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularMessageField(value: &self._itemType) }()
      case 2: try { try decoder.decodeRepeatedMessageField(value: &self.items) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try { if let v = self._itemType {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
    } }()
    if !self.items.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.items, fieldNumber: 2)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlValueList, rhs: BamlBridge_Cffi_V1_BamlValueList) -> Bool {
    if lhs._itemType != rhs._itemType {return false}
    if lhs.items != rhs.items {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlValueTuple: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlValueTuple"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}items\0\u{3}tuple_type\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeRepeatedMessageField(value: &self.items) }()
      case 2: try { try decoder.decodeSingularMessageField(value: &self._tupleType) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.items.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.items, fieldNumber: 1)
    }
    try { if let v = self._tupleType {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
    } }()
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlValueTuple, rhs: BamlBridge_Cffi_V1_BamlValueTuple) -> Bool {
    if lhs.items != rhs.items {return false}
    if lhs._tupleType != rhs._tupleType {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlOutboundMapEntry: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlOutboundMapEntry"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}key\0\u{1}value\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularStringField(value: &self.key) }()
      case 2: try { try decoder.decodeSingularMessageField(value: &self._value) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.key.isEmpty {
      try visitor.visitSingularStringField(value: self.key, fieldNumber: 1)
    }
    try { if let v = self._value {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
    } }()
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlOutboundMapEntry, rhs: BamlBridge_Cffi_V1_BamlOutboundMapEntry) -> Bool {
    if lhs.key != rhs.key {return false}
    if lhs._value != rhs._value {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlValueMap: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlValueMap"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{3}key_type\0\u{3}value_type\0\u{1}entries\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularMessageField(value: &self._keyType) }()
      case 2: try { try decoder.decodeSingularMessageField(value: &self._valueType) }()
      case 3: try { try decoder.decodeRepeatedMessageField(value: &self.entries) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try { if let v = self._keyType {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
    } }()
    try { if let v = self._valueType {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
    } }()
    if !self.entries.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.entries, fieldNumber: 3)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlValueMap, rhs: BamlBridge_Cffi_V1_BamlValueMap) -> Bool {
    if lhs._keyType != rhs._keyType {return false}
    if lhs._valueType != rhs._valueType {return false}
    if lhs.entries != rhs.entries {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlValueClass: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlValueClass"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}name\0\u{1}fields\0\u{3}type_args\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularStringField(value: &self.name) }()
      case 2: try { try decoder.decodeRepeatedMessageField(value: &self.fields) }()
      case 3: try { try decoder.decodeRepeatedMessageField(value: &self.typeArgs) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.name.isEmpty {
      try visitor.visitSingularStringField(value: self.name, fieldNumber: 1)
    }
    if !self.fields.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.fields, fieldNumber: 2)
    }
    if !self.typeArgs.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.typeArgs, fieldNumber: 3)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlValueClass, rhs: BamlBridge_Cffi_V1_BamlValueClass) -> Bool {
    if lhs.name != rhs.name {return false}
    if lhs.fields != rhs.fields {return false}
    if lhs.typeArgs != rhs.typeArgs {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlValueEnum: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlValueEnum"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}name\0\u{1}value\0\u{3}is_dynamic\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularStringField(value: &self.name) }()
      case 2: try { try decoder.decodeSingularStringField(value: &self.value) }()
      case 3: try { try decoder.decodeSingularBoolField(value: &self.isDynamic) }()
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
    if self.isDynamic != false {
      try visitor.visitSingularBoolField(value: self.isDynamic, fieldNumber: 3)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlValueEnum, rhs: BamlBridge_Cffi_V1_BamlValueEnum) -> Bool {
    if lhs.name != rhs.name {return false}
    if lhs.value != rhs.value {return false}
    if lhs.isDynamic != rhs.isDynamic {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlValueUnionVariant: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlValueUnionVariant"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}name\0\u{3}is_optional\0\u{3}is_single_pattern\0\u{3}self_type\0\u{3}value_option_name\0\u{1}value\0\u{4}\u{2}selected_option_index\0\u{c}\u{7}\u{1}")

  fileprivate class _StorageClass {
    var _name: String = String()
    var _isOptional: Bool = false
    var _isSinglePattern: Bool = false
    var _selfType: BamlBridge_Cffi_V1_BamlTy? = nil
    var _valueOptionName: String = String()
    var _value: BamlBridge_Cffi_V1_BamlOutboundValue? = nil
    var _selectedOptionIndex: UInt32? = nil

      static nonisolated(unsafe) let defaultInstance = _StorageClass()

    private init() {}

    init(copying source: _StorageClass) {
      _name = source._name
      _isOptional = source._isOptional
      _isSinglePattern = source._isSinglePattern
      _selfType = source._selfType
      _valueOptionName = source._valueOptionName
      _value = source._value
      _selectedOptionIndex = source._selectedOptionIndex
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
        case 1: try { try decoder.decodeSingularStringField(value: &_storage._name) }()
        case 2: try { try decoder.decodeSingularBoolField(value: &_storage._isOptional) }()
        case 3: try { try decoder.decodeSingularBoolField(value: &_storage._isSinglePattern) }()
        case 4: try { try decoder.decodeSingularMessageField(value: &_storage._selfType) }()
        case 5: try { try decoder.decodeSingularStringField(value: &_storage._valueOptionName) }()
        case 6: try { try decoder.decodeSingularMessageField(value: &_storage._value) }()
        case 8: try { try decoder.decodeSingularUInt32Field(value: &_storage._selectedOptionIndex) }()
        default: break
        }
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try withExtendedLifetime(_storage) { (_storage: _StorageClass) in
      if !_storage._name.isEmpty {
        try visitor.visitSingularStringField(value: _storage._name, fieldNumber: 1)
      }
      if _storage._isOptional != false {
        try visitor.visitSingularBoolField(value: _storage._isOptional, fieldNumber: 2)
      }
      if _storage._isSinglePattern != false {
        try visitor.visitSingularBoolField(value: _storage._isSinglePattern, fieldNumber: 3)
      }
      try { if let v = _storage._selfType {
        try visitor.visitSingularMessageField(value: v, fieldNumber: 4)
      } }()
      if !_storage._valueOptionName.isEmpty {
        try visitor.visitSingularStringField(value: _storage._valueOptionName, fieldNumber: 5)
      }
      try { if let v = _storage._value {
        try visitor.visitSingularMessageField(value: v, fieldNumber: 6)
      } }()
      try { if let v = _storage._selectedOptionIndex {
        try visitor.visitSingularUInt32Field(value: v, fieldNumber: 8)
      } }()
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlValueUnionVariant, rhs: BamlBridge_Cffi_V1_BamlValueUnionVariant) -> Bool {
    if lhs._storage !== rhs._storage {
      let storagesAreEqual: Bool = withExtendedLifetime((lhs._storage, rhs._storage)) { (_args: (_StorageClass, _StorageClass)) in
        let _storage = _args.0
        let rhs_storage = _args.1
        if _storage._name != rhs_storage._name {return false}
        if _storage._isOptional != rhs_storage._isOptional {return false}
        if _storage._isSinglePattern != rhs_storage._isSinglePattern {return false}
        if _storage._selfType != rhs_storage._selfType {return false}
        if _storage._valueOptionName != rhs_storage._valueOptionName {return false}
        if _storage._value != rhs_storage._value {return false}
        if _storage._selectedOptionIndex != rhs_storage._selectedOptionIndex {return false}
        return true
      }
      if !storagesAreEqual {return false}
    }
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlValueMedia: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlValueMedia"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}media\0\u{3}mime_type\0\u{1}url\0\u{1}base64\0\u{4}\u{2}file_content\0\u{b}file\0\u{c}\u{5}\u{1}")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularEnumField(value: &self.media) }()
      case 2: try { try decoder.decodeSingularStringField(value: &self._mimeType) }()
      case 3: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .url(v)
        }
      }()
      case 4: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .base64(v)
        }
      }()
      case 6: try {
        var v: BamlBridge_Cffi_V1_BamlValueMediaFileContent?
        var hadOneofValue = false
        if let current = self.value {
          hadOneofValue = true
          if case .fileContent(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.value = .fileContent(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if self.media != .mediaTypeUnspecified {
      try visitor.visitSingularEnumField(value: self.media, fieldNumber: 1)
    }
    try { if let v = self._mimeType {
      try visitor.visitSingularStringField(value: v, fieldNumber: 2)
    } }()
    switch self.value {
    case .url?: try {
      guard case .url(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 3)
    }()
    case .base64?: try {
      guard case .base64(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 4)
    }()
    case .fileContent?: try {
      guard case .fileContent(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 6)
    }()
    case nil: break
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlValueMedia, rhs: BamlBridge_Cffi_V1_BamlValueMedia) -> Bool {
    if lhs.media != rhs.media {return false}
    if lhs._mimeType != rhs._mimeType {return false}
    if lhs.value != rhs.value {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlValueMediaFileContent: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlValueMediaFileContent"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}name\0\u{1}base64\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularStringField(value: &self.name) }()
      case 2: try { try decoder.decodeSingularStringField(value: &self.base64) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.name.isEmpty {
      try visitor.visitSingularStringField(value: self.name, fieldNumber: 1)
    }
    if !self.base64.isEmpty {
      try visitor.visitSingularStringField(value: self.base64, fieldNumber: 2)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlValueMediaFileContent, rhs: BamlBridge_Cffi_V1_BamlValueMediaFileContent) -> Bool {
    if lhs.name != rhs.name {return false}
    if lhs.base64 != rhs.base64 {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlValuePromptAst: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlValuePromptAst"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}simple\0\u{1}message\0\u{1}multiple\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try {
        var v: BamlBridge_Cffi_V1_BamlValuePromptAstSimple?
        var hadOneofValue = false
        if let current = self.value {
          hadOneofValue = true
          if case .simple(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.value = .simple(v)
        }
      }()
      case 2: try {
        var v: BamlBridge_Cffi_V1_BamlValuePromptAstMessage?
        var hadOneofValue = false
        if let current = self.value {
          hadOneofValue = true
          if case .message(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.value = .message(v)
        }
      }()
      case 3: try {
        var v: BamlBridge_Cffi_V1_BamlValuePromptAstMultiple?
        var hadOneofValue = false
        if let current = self.value {
          hadOneofValue = true
          if case .multiple(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.value = .multiple(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    switch self.value {
    case .simple?: try {
      guard case .simple(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
    }()
    case .message?: try {
      guard case .message(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
    }()
    case .multiple?: try {
      guard case .multiple(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 3)
    }()
    case nil: break
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlValuePromptAst, rhs: BamlBridge_Cffi_V1_BamlValuePromptAst) -> Bool {
    if lhs.value != rhs.value {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlValuePromptAstMessage: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlValuePromptAstMessage"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}role\0\u{1}content\0\u{3}metadata_as_json\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularStringField(value: &self.role) }()
      case 2: try { try decoder.decodeSingularMessageField(value: &self._content) }()
      case 3: try { try decoder.decodeSingularStringField(value: &self.metadataAsJson) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.role.isEmpty {
      try visitor.visitSingularStringField(value: self.role, fieldNumber: 1)
    }
    try { if let v = self._content {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
    } }()
    if !self.metadataAsJson.isEmpty {
      try visitor.visitSingularStringField(value: self.metadataAsJson, fieldNumber: 3)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlValuePromptAstMessage, rhs: BamlBridge_Cffi_V1_BamlValuePromptAstMessage) -> Bool {
    if lhs.role != rhs.role {return false}
    if lhs._content != rhs._content {return false}
    if lhs.metadataAsJson != rhs.metadataAsJson {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlValuePromptAstMultiple: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlValuePromptAstMultiple"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}items\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeRepeatedMessageField(value: &self.items) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.items.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.items, fieldNumber: 1)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlValuePromptAstMultiple, rhs: BamlBridge_Cffi_V1_BamlValuePromptAstMultiple) -> Bool {
    if lhs.items != rhs.items {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlValuePromptAstSimple: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlValuePromptAstSimple"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}string\0\u{1}media\0\u{1}multiple\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.value != nil {try decoder.handleConflictingOneOf()}
          self.value = .string(v)
        }
      }()
      case 2: try {
        var v: BamlBridge_Cffi_V1_BamlValueMedia?
        var hadOneofValue = false
        if let current = self.value {
          hadOneofValue = true
          if case .media(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.value = .media(v)
        }
      }()
      case 3: try {
        var v: BamlBridge_Cffi_V1_BamlValuePromptAstSimpleMultiple?
        var hadOneofValue = false
        if let current = self.value {
          hadOneofValue = true
          if case .multiple(let m) = current {v = m}
        }
        try decoder.decodeSingularMessageField(value: &v)
        if let v = v {
          if hadOneofValue {try decoder.handleConflictingOneOf()}
          self.value = .multiple(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    switch self.value {
    case .string?: try {
      guard case .string(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 1)
    }()
    case .media?: try {
      guard case .media(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
    }()
    case .multiple?: try {
      guard case .multiple(let v)? = self.value else { preconditionFailure() }
      try visitor.visitSingularMessageField(value: v, fieldNumber: 3)
    }()
    case nil: break
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlValuePromptAstSimple, rhs: BamlBridge_Cffi_V1_BamlValuePromptAstSimple) -> Bool {
    if lhs.value != rhs.value {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlValuePromptAstSimpleMultiple: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlValuePromptAstSimpleMultiple"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}items\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeRepeatedMessageField(value: &self.items) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.items.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.items, fieldNumber: 1)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlValuePromptAstSimpleMultiple, rhs: BamlBridge_Cffi_V1_BamlValuePromptAstSimpleMultiple) -> Bool {
    if lhs.items != rhs.items {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlToHostCall: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlToHostCall"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}args\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeRepeatedMessageField(value: &self.args) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.args.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.args, fieldNumber: 1)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlToHostCall, rhs: BamlBridge_Cffi_V1_BamlToHostCall) -> Bool {
    if lhs.args != rhs.args {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_HostInvocation: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".HostInvocation"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{3}host_value_key\0\u{3}callback_id\0\u{3}application_args\0\u{3}effective_state\0\u{3}host_environment\0\u{1}cancel\0\u{3}deadline_ns\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularUInt64Field(value: &self.hostValueKey) }()
      case 2: try { try decoder.decodeSingularUInt32Field(value: &self.callbackID) }()
      case 3: try { try decoder.decodeSingularBytesField(value: &self.applicationArgs) }()
      case 4: try { try decoder.decodeSingularUInt64Field(value: &self.effectiveState) }()
      case 5: try { try decoder.decodeSingularUInt64Field(value: &self.hostEnvironment) }()
      case 6: try { try decoder.decodeSingularMessageField(value: &self._cancel) }()
      case 7: try { try decoder.decodeSingularUInt64Field(value: &self._deadlineNs) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if self.hostValueKey != 0 {
      try visitor.visitSingularUInt64Field(value: self.hostValueKey, fieldNumber: 1)
    }
    if self.callbackID != 0 {
      try visitor.visitSingularUInt32Field(value: self.callbackID, fieldNumber: 2)
    }
    if !self.applicationArgs.isEmpty {
      try visitor.visitSingularBytesField(value: self.applicationArgs, fieldNumber: 3)
    }
    if self.effectiveState != 0 {
      try visitor.visitSingularUInt64Field(value: self.effectiveState, fieldNumber: 4)
    }
    if self.hostEnvironment != 0 {
      try visitor.visitSingularUInt64Field(value: self.hostEnvironment, fieldNumber: 5)
    }
    try { if let v = self._cancel {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 6)
    } }()
    try { if let v = self._deadlineNs {
      try visitor.visitSingularUInt64Field(value: v, fieldNumber: 7)
    } }()
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_HostInvocation, rhs: BamlBridge_Cffi_V1_HostInvocation) -> Bool {
    if lhs.hostValueKey != rhs.hostValueKey {return false}
    if lhs.callbackID != rhs.callbackID {return false}
    if lhs.applicationArgs != rhs.applicationArgs {return false}
    if lhs.effectiveState != rhs.effectiveState {return false}
    if lhs.hostEnvironment != rhs.hostEnvironment {return false}
    if lhs._cancel != rhs._cancel {return false}
    if lhs._deadlineNs != rhs._deadlineNs {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlToHostArg: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlToHostArg"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}value\0\u{3}arg_name\0\u{3}is_optional_arg\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularMessageField(value: &self._value) }()
      case 2: try { try decoder.decodeSingularStringField(value: &self.argName) }()
      case 3: try { try decoder.decodeSingularBoolField(value: &self.isOptionalArg) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try { if let v = self._value {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
    } }()
    if !self.argName.isEmpty {
      try visitor.visitSingularStringField(value: self.argName, fieldNumber: 2)
    }
    if self.isOptionalArg != false {
      try visitor.visitSingularBoolField(value: self.isOptionalArg, fieldNumber: 3)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlToHostArg, rhs: BamlBridge_Cffi_V1_BamlToHostArg) -> Bool {
    if lhs._value != rhs._value {return false}
    if lhs.argName != rhs.argName {return false}
    if lhs.isOptionalArg != rhs.isOptionalArg {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlLiteralValue: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlLiteralValue"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{3}string_value\0\u{3}int_value\0\u{3}bool_value\0\u{3}bigint_value\0\u{3}float_value\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.literal != nil {try decoder.handleConflictingOneOf()}
          self.literal = .stringValue(v)
        }
      }()
      case 2: try {
        var v: Int64?
        try decoder.decodeSingularInt64Field(value: &v)
        if let v = v {
          if self.literal != nil {try decoder.handleConflictingOneOf()}
          self.literal = .intValue(v)
        }
      }()
      case 3: try {
        var v: Bool?
        try decoder.decodeSingularBoolField(value: &v)
        if let v = v {
          if self.literal != nil {try decoder.handleConflictingOneOf()}
          self.literal = .boolValue(v)
        }
      }()
      case 4: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.literal != nil {try decoder.handleConflictingOneOf()}
          self.literal = .bigintValue(v)
        }
      }()
      case 5: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.literal != nil {try decoder.handleConflictingOneOf()}
          self.literal = .floatValue(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    switch self.literal {
    case .stringValue?: try {
      guard case .stringValue(let v)? = self.literal else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 1)
    }()
    case .intValue?: try {
      guard case .intValue(let v)? = self.literal else { preconditionFailure() }
      try visitor.visitSingularInt64Field(value: v, fieldNumber: 2)
    }()
    case .boolValue?: try {
      guard case .boolValue(let v)? = self.literal else { preconditionFailure() }
      try visitor.visitSingularBoolField(value: v, fieldNumber: 3)
    }()
    case .bigintValue?: try {
      guard case .bigintValue(let v)? = self.literal else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 4)
    }()
    case .floatValue?: try {
      guard case .floatValue(let v)? = self.literal else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 5)
    }()
    case nil: break
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlLiteralValue, rhs: BamlBridge_Cffi_V1_BamlLiteralValue) -> Bool {
    if lhs.literal != rhs.literal {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}
