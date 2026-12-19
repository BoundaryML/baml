// swiftlint:disable all

import SwiftProtobuf

fileprivate nonisolated struct _GeneratedWithProtocGenSwiftVersion: SwiftProtobuf.ProtobufAPIVersionCheck {
  struct _2: SwiftProtobuf.ProtobufAPIVersion_2 {}
  typealias Version = _2
}

nonisolated enum BamlBridge_Cffi_V1_BamlTyPrimitiveKind: SwiftProtobuf.Enum, Swift.CaseIterable {
  typealias RawValue = Int
  case bamlTyPrimitiveUnspecified
  case bamlTyPrimitiveString
  case bamlTyPrimitiveInt
  case bamlTyPrimitiveFloat
  case bamlTyPrimitiveBool
  case bamlTyPrimitiveNull
  case bamlTyPrimitiveBytes
  case bamlTyPrimitiveBigint
  case UNRECOGNIZED(Int)

  init() {
    self = .bamlTyPrimitiveUnspecified
  }

  init?(rawValue: Int) {
    switch rawValue {
    case 0: self = .bamlTyPrimitiveUnspecified
    case 1: self = .bamlTyPrimitiveString
    case 2: self = .bamlTyPrimitiveInt
    case 3: self = .bamlTyPrimitiveFloat
    case 4: self = .bamlTyPrimitiveBool
    case 5: self = .bamlTyPrimitiveNull
    case 6: self = .bamlTyPrimitiveBytes
    case 7: self = .bamlTyPrimitiveBigint
    default: self = .UNRECOGNIZED(rawValue)
    }
  }

  var rawValue: Int {
    switch self {
    case .bamlTyPrimitiveUnspecified: return 0
    case .bamlTyPrimitiveString: return 1
    case .bamlTyPrimitiveInt: return 2
    case .bamlTyPrimitiveFloat: return 3
    case .bamlTyPrimitiveBool: return 4
    case .bamlTyPrimitiveNull: return 5
    case .bamlTyPrimitiveBytes: return 6
    case .bamlTyPrimitiveBigint: return 7
    case .UNRECOGNIZED(let i): return i
    }
  }

  static let allCases: [BamlBridge_Cffi_V1_BamlTyPrimitiveKind] = [
    .bamlTyPrimitiveUnspecified,
    .bamlTyPrimitiveString,
    .bamlTyPrimitiveInt,
    .bamlTyPrimitiveFloat,
    .bamlTyPrimitiveBool,
    .bamlTyPrimitiveNull,
    .bamlTyPrimitiveBytes,
    .bamlTyPrimitiveBigint,
  ]

}

nonisolated enum BamlBridge_Cffi_V1_BamlTyMediaKind: SwiftProtobuf.Enum, Swift.CaseIterable {
  typealias RawValue = Int
  case unspecified
  case image
  case audio
  case video
  case pdf
  case generic
  case UNRECOGNIZED(Int)

  init() {
    self = .unspecified
  }

  init?(rawValue: Int) {
    switch rawValue {
    case 0: self = .unspecified
    case 1: self = .image
    case 2: self = .audio
    case 3: self = .video
    case 4: self = .pdf
    case 5: self = .generic
    default: self = .UNRECOGNIZED(rawValue)
    }
  }

  var rawValue: Int {
    switch self {
    case .unspecified: return 0
    case .image: return 1
    case .audio: return 2
    case .video: return 3
    case .pdf: return 4
    case .generic: return 5
    case .UNRECOGNIZED(let i): return i
    }
  }

  static let allCases: [BamlBridge_Cffi_V1_BamlTyMediaKind] = [
    .unspecified,
    .image,
    .audio,
    .video,
    .pdf,
    .generic,
  ]

}

nonisolated enum BamlBridge_Cffi_V1_BamlTyFunctionParamMode: SwiftProtobuf.Enum, Swift.CaseIterable {
  typealias RawValue = Int
  case unspecified
  case `required`
  case `optional`
  case UNRECOGNIZED(Int)

  init() {
    self = .unspecified
  }

  init?(rawValue: Int) {
    switch rawValue {
    case 0: self = .unspecified
    case 1: self = .required
    case 2: self = .optional
    default: self = .UNRECOGNIZED(rawValue)
    }
  }

  var rawValue: Int {
    switch self {
    case .unspecified: return 0
    case .required: return 1
    case .optional: return 2
    case .UNRECOGNIZED(let i): return i
    }
  }

  static let allCases: [BamlBridge_Cffi_V1_BamlTyFunctionParamMode] = [
    .unspecified,
    .required,
    .optional,
  ]

}

nonisolated struct BamlBridge_Cffi_V1_BamlTy: @unchecked Sendable {

  var ty: OneOf_Ty? {
    get {return _storage._ty}
    set {_uniqueStorage()._ty = newValue}
  }

  var primitive: BamlBridge_Cffi_V1_BamlTyPrimitive {
    get {
      if case .primitive(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyPrimitive()
    }
    set {_uniqueStorage()._ty = .primitive(newValue)}
  }

  var classTy: BamlBridge_Cffi_V1_BamlTyClass {
    get {
      if case .classTy(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyClass()
    }
    set {_uniqueStorage()._ty = .classTy(newValue)}
  }

  var `enum`: BamlBridge_Cffi_V1_BamlTyEnum {
    get {
      if case .enum(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyEnum()
    }
    set {_uniqueStorage()._ty = .enum(newValue)}
  }

  var list: BamlBridge_Cffi_V1_BamlTyList {
    get {
      if case .list(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyList()
    }
    set {_uniqueStorage()._ty = .list(newValue)}
  }

  var map: BamlBridge_Cffi_V1_BamlTyMap {
    get {
      if case .map(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyMap()
    }
    set {_uniqueStorage()._ty = .map(newValue)}
  }

  var optional: BamlBridge_Cffi_V1_BamlTyOptional {
    get {
      if case .optional(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyOptional()
    }
    set {_uniqueStorage()._ty = .optional(newValue)}
  }

  var union: BamlBridge_Cffi_V1_BamlTyUnion {
    get {
      if case .union(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyUnion()
    }
    set {_uniqueStorage()._ty = .union(newValue)}
  }

  var literal: BamlBridge_Cffi_V1_BamlTyLiteral {
    get {
      if case .literal(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyLiteral()
    }
    set {_uniqueStorage()._ty = .literal(newValue)}
  }

  var typeAlias: BamlBridge_Cffi_V1_BamlTyTypeAlias {
    get {
      if case .typeAlias(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyTypeAlias()
    }
    set {_uniqueStorage()._ty = .typeAlias(newValue)}
  }

  var unknown: BamlBridge_Cffi_V1_BamlTyUnknown {
    get {
      if case .unknown(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyUnknown()
    }
    set {_uniqueStorage()._ty = .unknown(newValue)}
  }

  var media: BamlBridge_Cffi_V1_BamlTyMedia {
    get {
      if case .media(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyMedia()
    }
    set {_uniqueStorage()._ty = .media(newValue)}
  }

  var interface: BamlBridge_Cffi_V1_BamlTyInterface {
    get {
      if case .interface(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyInterface()
    }
    set {_uniqueStorage()._ty = .interface(newValue)}
  }

  var enumVariant: BamlBridge_Cffi_V1_BamlTyEnumVariant {
    get {
      if case .enumVariant(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyEnumVariant()
    }
    set {_uniqueStorage()._ty = .enumVariant(newValue)}
  }

  var function: BamlBridge_Cffi_V1_BamlTyFunction {
    get {
      if case .function(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyFunction()
    }
    set {_uniqueStorage()._ty = .function(newValue)}
  }

  var future: BamlBridge_Cffi_V1_BamlTyFuture {
    get {
      if case .future(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyFuture()
    }
    set {_uniqueStorage()._ty = .future(newValue)}
  }

  var metaType: BamlBridge_Cffi_V1_BamlTyMetaType {
    get {
      if case .metaType(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyMetaType()
    }
    set {_uniqueStorage()._ty = .metaType(newValue)}
  }

  var resource: BamlBridge_Cffi_V1_BamlTyResource {
    get {
      if case .resource(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyResource()
    }
    set {_uniqueStorage()._ty = .resource(newValue)}
  }

  var promptAst: BamlBridge_Cffi_V1_BamlTyPromptAst {
    get {
      if case .promptAst(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyPromptAst()
    }
    set {_uniqueStorage()._ty = .promptAst(newValue)}
  }

  var typeVar: BamlBridge_Cffi_V1_BamlTyTypeVar {
    get {
      if case .typeVar(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyTypeVar()
    }
    set {_uniqueStorage()._ty = .typeVar(newValue)}
  }

  var associatedTypeProjection: BamlBridge_Cffi_V1_BamlTyAssociatedTypeProjection {
    get {
      if case .associatedTypeProjection(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyAssociatedTypeProjection()
    }
    set {_uniqueStorage()._ty = .associatedTypeProjection(newValue)}
  }

  var never: BamlBridge_Cffi_V1_BamlTyNever {
    get {
      if case .never(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyNever()
    }
    set {_uniqueStorage()._ty = .never(newValue)}
  }

  var tuple: BamlBridge_Cffi_V1_BamlTyTuple {
    get {
      if case .tuple(let v)? = _storage._ty {return v}
      return BamlBridge_Cffi_V1_BamlTyTuple()
    }
    set {_uniqueStorage()._ty = .tuple(newValue)}
  }

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Ty: Equatable, Sendable {
    case primitive(BamlBridge_Cffi_V1_BamlTyPrimitive)
    case classTy(BamlBridge_Cffi_V1_BamlTyClass)
    case `enum`(BamlBridge_Cffi_V1_BamlTyEnum)
    case list(BamlBridge_Cffi_V1_BamlTyList)
    case map(BamlBridge_Cffi_V1_BamlTyMap)
    case optional(BamlBridge_Cffi_V1_BamlTyOptional)
    case union(BamlBridge_Cffi_V1_BamlTyUnion)
    case literal(BamlBridge_Cffi_V1_BamlTyLiteral)
    case typeAlias(BamlBridge_Cffi_V1_BamlTyTypeAlias)
    case unknown(BamlBridge_Cffi_V1_BamlTyUnknown)
    case media(BamlBridge_Cffi_V1_BamlTyMedia)
    case interface(BamlBridge_Cffi_V1_BamlTyInterface)
    case enumVariant(BamlBridge_Cffi_V1_BamlTyEnumVariant)
    case function(BamlBridge_Cffi_V1_BamlTyFunction)
    case future(BamlBridge_Cffi_V1_BamlTyFuture)
    case metaType(BamlBridge_Cffi_V1_BamlTyMetaType)
    case resource(BamlBridge_Cffi_V1_BamlTyResource)
    case promptAst(BamlBridge_Cffi_V1_BamlTyPromptAst)
    case typeVar(BamlBridge_Cffi_V1_BamlTyTypeVar)
    case associatedTypeProjection(BamlBridge_Cffi_V1_BamlTyAssociatedTypeProjection)
    case never(BamlBridge_Cffi_V1_BamlTyNever)
    case tuple(BamlBridge_Cffi_V1_BamlTyTuple)

  }

  init() {}

  fileprivate var _storage = _StorageClass.defaultInstance
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyPrimitive: Sendable {

  var kind: BamlBridge_Cffi_V1_BamlTyPrimitiveKind = .bamlTyPrimitiveUnspecified

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyClass: Sendable {

  var head: BamlBridge_Cffi_V1_BamlTyClass.OneOf_Head? = nil

  var name: String {
    get {
      if case .name(let v)? = head {return v}
      return String()
    }
    set {head = .name(newValue)}
  }

  var live: UInt64 {
    get {
      if case .live(let v)? = head {return v}
      return 0
    }
    set {head = .live(newValue)}
  }

  var anonymousLabel: String {
    get {
      if case .anonymousLabel(let v)? = head {return v}
      return String()
    }
    set {head = .anonymousLabel(newValue)}
  }

  var typeArgs: [BamlBridge_Cffi_V1_BamlTy] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Head: Equatable, Sendable {
    case name(String)
    case live(UInt64)
    case anonymousLabel(String)

  }

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyTypeAlias: Sendable {

  var head: BamlBridge_Cffi_V1_BamlTyTypeAlias.OneOf_Head? = nil

  var name: String {
    get {
      if case .name(let v)? = head {return v}
      return String()
    }
    set {head = .name(newValue)}
  }

  var live: UInt64 {
    get {
      if case .live(let v)? = head {return v}
      return 0
    }
    set {head = .live(newValue)}
  }

  var anonymousLabel: String {
    get {
      if case .anonymousLabel(let v)? = head {return v}
      return String()
    }
    set {head = .anonymousLabel(newValue)}
  }

  var typeArgs: [BamlBridge_Cffi_V1_BamlTy] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Head: Equatable, Sendable {
    case name(String)
    case live(UInt64)
    case anonymousLabel(String)

  }

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyEnum: Sendable {

  var head: BamlBridge_Cffi_V1_BamlTyEnum.OneOf_Head? = nil

  var name: String {
    get {
      if case .name(let v)? = head {return v}
      return String()
    }
    set {head = .name(newValue)}
  }

  var live: UInt64 {
    get {
      if case .live(let v)? = head {return v}
      return 0
    }
    set {head = .live(newValue)}
  }

  var anonymousLabel: String {
    get {
      if case .anonymousLabel(let v)? = head {return v}
      return String()
    }
    set {head = .anonymousLabel(newValue)}
  }

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Head: Equatable, Sendable {
    case name(String)
    case live(UInt64)
    case anonymousLabel(String)

  }

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyList: @unchecked Sendable {

  var item: BamlBridge_Cffi_V1_BamlTy {
    get {_storage._item ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_uniqueStorage()._item = newValue}
  }
  var hasItem: Bool {_storage._item != nil}
  mutating func clearItem() {_uniqueStorage()._item = nil}

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _storage = _StorageClass.defaultInstance
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyMap: @unchecked Sendable {

  var key: BamlBridge_Cffi_V1_BamlTy {
    get {_storage._key ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_uniqueStorage()._key = newValue}
  }
  var hasKey: Bool {_storage._key != nil}
  mutating func clearKey() {_uniqueStorage()._key = nil}

  var value: BamlBridge_Cffi_V1_BamlTy {
    get {_storage._value ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_uniqueStorage()._value = newValue}
  }
  var hasValue: Bool {_storage._value != nil}
  mutating func clearValue() {_uniqueStorage()._value = nil}

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _storage = _StorageClass.defaultInstance
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyOptional: @unchecked Sendable {

  var inner: BamlBridge_Cffi_V1_BamlTy {
    get {_storage._inner ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_uniqueStorage()._inner = newValue}
  }
  var hasInner: Bool {_storage._inner != nil}
  mutating func clearInner() {_uniqueStorage()._inner = nil}

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _storage = _StorageClass.defaultInstance
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyUnion: Sendable {

  var options: [BamlBridge_Cffi_V1_BamlTy] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyTuple: Sendable {

  var items: [BamlBridge_Cffi_V1_BamlTy] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyUnknown: Sendable {

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyLiteral: Sendable {

  var literal: BamlBridge_Cffi_V1_BamlTyLiteral.OneOf_Literal? = nil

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

nonisolated struct BamlBridge_Cffi_V1_BamlTyMedia: Sendable {

  var kind: BamlBridge_Cffi_V1_BamlTyMediaKind = .unspecified

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyInterface: Sendable {

  var head: BamlBridge_Cffi_V1_BamlTyInterface.OneOf_Head? = nil

  var name: String {
    get {
      if case .name(let v)? = head {return v}
      return String()
    }
    set {head = .name(newValue)}
  }

  var live: UInt64 {
    get {
      if case .live(let v)? = head {return v}
      return 0
    }
    set {head = .live(newValue)}
  }

  var anonymousLabel: String {
    get {
      if case .anonymousLabel(let v)? = head {return v}
      return String()
    }
    set {head = .anonymousLabel(newValue)}
  }

  var typeArgs: [BamlBridge_Cffi_V1_BamlTy] = []

  var bindings: [BamlBridge_Cffi_V1_BamlTyAssociatedBinding] = []

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Head: Equatable, Sendable {
    case name(String)
    case live(UInt64)
    case anonymousLabel(String)

  }

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyAssociatedBinding: Sendable {

  var name: String = String()

  var ty: BamlBridge_Cffi_V1_BamlTy {
    get {_ty ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_ty = newValue}
  }
  var hasTy: Bool {self._ty != nil}
  mutating func clearTy() {self._ty = nil}

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _ty: BamlBridge_Cffi_V1_BamlTy? = nil
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyEnumVariant: Sendable {

  var head: BamlBridge_Cffi_V1_BamlTyEnumVariant.OneOf_Head? = nil

  var name: String {
    get {
      if case .name(let v)? = head {return v}
      return String()
    }
    set {head = .name(newValue)}
  }

  var live: UInt64 {
    get {
      if case .live(let v)? = head {return v}
      return 0
    }
    set {head = .live(newValue)}
  }

  var anonymousLabel: String {
    get {
      if case .anonymousLabel(let v)? = head {return v}
      return String()
    }
    set {head = .anonymousLabel(newValue)}
  }

  var variant: String = String()

  var unknownFields = SwiftProtobuf.UnknownStorage()

  nonisolated enum OneOf_Head: Equatable, Sendable {
    case name(String)
    case live(UInt64)
    case anonymousLabel(String)

  }

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyFunctionParam: Sendable {

  var name: String {
    get {_name ?? String()}
    set {_name = newValue}
  }
  var hasName: Bool {self._name != nil}
  mutating func clearName() {self._name = nil}

  var ty: BamlBridge_Cffi_V1_BamlTy {
    get {_ty ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_ty = newValue}
  }
  var hasTy: Bool {self._ty != nil}
  mutating func clearTy() {self._ty = nil}

  var mode: BamlBridge_Cffi_V1_BamlTyFunctionParamMode = .unspecified

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _name: String? = nil
  fileprivate var _ty: BamlBridge_Cffi_V1_BamlTy? = nil
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyFunction: @unchecked Sendable {

  var genericParams: [String] {
    get {_storage._genericParams}
    set {_uniqueStorage()._genericParams = newValue}
  }

  var params: [BamlBridge_Cffi_V1_BamlTyFunctionParam] {
    get {_storage._params}
    set {_uniqueStorage()._params = newValue}
  }

  var ret: BamlBridge_Cffi_V1_BamlTy {
    get {_storage._ret ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_uniqueStorage()._ret = newValue}
  }
  var hasRet: Bool {_storage._ret != nil}
  mutating func clearRet() {_uniqueStorage()._ret = nil}

  var `throws`: BamlBridge_Cffi_V1_BamlTy {
    get {_storage._throws ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_uniqueStorage()._throws = newValue}
  }
  var hasThrows: Bool {_storage._throws != nil}
  mutating func clearThrows() {_uniqueStorage()._throws = nil}

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _storage = _StorageClass.defaultInstance
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyFuture: @unchecked Sendable {

  var value: BamlBridge_Cffi_V1_BamlTy {
    get {_storage._value ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_uniqueStorage()._value = newValue}
  }
  var hasValue: Bool {_storage._value != nil}
  mutating func clearValue() {_uniqueStorage()._value = nil}

  var error: BamlBridge_Cffi_V1_BamlTy {
    get {_storage._error ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_uniqueStorage()._error = newValue}
  }
  var hasError: Bool {_storage._error != nil}
  mutating func clearError() {_uniqueStorage()._error = nil}

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _storage = _StorageClass.defaultInstance
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyMetaType: Sendable {

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyResource: Sendable {

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyPromptAst: Sendable {

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyTypeVar: Sendable {

  var name: String = String()

  var index: UInt32 = 0

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyAssociatedTypeProjection: @unchecked Sendable {

  var base: BamlBridge_Cffi_V1_BamlTy {
    get {_storage._base ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_uniqueStorage()._base = newValue}
  }
  var hasBase: Bool {_storage._base != nil}
  mutating func clearBase() {_uniqueStorage()._base = nil}

  var interface: BamlBridge_Cffi_V1_BamlTy {
    get {_storage._interface ?? BamlBridge_Cffi_V1_BamlTy()}
    set {_uniqueStorage()._interface = newValue}
  }
  var hasInterface: Bool {_storage._interface != nil}
  mutating func clearInterface() {_uniqueStorage()._interface = nil}

  var member: String {
    get {_storage._member}
    set {_uniqueStorage()._member = newValue}
  }

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}

  fileprivate var _storage = _StorageClass.defaultInstance
}

nonisolated struct BamlBridge_Cffi_V1_BamlTyNever: Sendable {

  var unknownFields = SwiftProtobuf.UnknownStorage()

  init() {}
}

fileprivate nonisolated let _protobuf_package = "baml_bridge.cffi.v1"

nonisolated extension BamlBridge_Cffi_V1_BamlTyPrimitiveKind: SwiftProtobuf._ProtoNameProviding {
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{2}\0BAML_TY_PRIMITIVE_UNSPECIFIED\0\u{1}BAML_TY_PRIMITIVE_STRING\0\u{1}BAML_TY_PRIMITIVE_INT\0\u{1}BAML_TY_PRIMITIVE_FLOAT\0\u{1}BAML_TY_PRIMITIVE_BOOL\0\u{1}BAML_TY_PRIMITIVE_NULL\0\u{1}BAML_TY_PRIMITIVE_BYTES\0\u{1}BAML_TY_PRIMITIVE_BIGINT\0")
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyMediaKind: SwiftProtobuf._ProtoNameProviding {
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{2}\0BAML_TY_MEDIA_KIND_UNSPECIFIED\0\u{1}BAML_TY_MEDIA_KIND_IMAGE\0\u{1}BAML_TY_MEDIA_KIND_AUDIO\0\u{1}BAML_TY_MEDIA_KIND_VIDEO\0\u{1}BAML_TY_MEDIA_KIND_PDF\0\u{1}BAML_TY_MEDIA_KIND_GENERIC\0")
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyFunctionParamMode: SwiftProtobuf._ProtoNameProviding {
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{2}\0BAML_TY_FUNCTION_PARAM_MODE_UNSPECIFIED\0\u{1}BAML_TY_FUNCTION_PARAM_MODE_REQUIRED\0\u{1}BAML_TY_FUNCTION_PARAM_MODE_OPTIONAL\0")
}

nonisolated extension BamlBridge_Cffi_V1_BamlTy: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTy"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}primitive\0\u{3}class_ty\0\u{1}enum\0\u{1}list\0\u{1}map\0\u{1}optional\0\u{1}union\0\u{1}literal\0\u{3}type_alias\0\u{1}unknown\0\u{1}media\0\u{1}interface\0\u{3}enum_variant\0\u{1}function\0\u{1}future\0\u{4}\u{2}meta_type\0\u{1}resource\0\u{3}prompt_ast\0\u{4}\u{3}type_var\0\u{3}associated_type_projection\0\u{1}never\0\u{1}tuple\0\u{b}void\0\u{b}rust_type\0\u{c}\u{14}\u{1}\u{c}\u{10}\u{1}")

  fileprivate class _StorageClass {
    var _ty: BamlBridge_Cffi_V1_BamlTy.OneOf_Ty?

      static nonisolated(unsafe) let defaultInstance = _StorageClass()

    private init() {}

    init(copying source: _StorageClass) {
      _ty = source._ty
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
        case 1: try {
          var v: BamlBridge_Cffi_V1_BamlTyPrimitive?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .primitive(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .primitive(v)
          }
        }()
        case 2: try {
          var v: BamlBridge_Cffi_V1_BamlTyClass?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .classTy(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .classTy(v)
          }
        }()
        case 3: try {
          var v: BamlBridge_Cffi_V1_BamlTyEnum?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .enum(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .enum(v)
          }
        }()
        case 4: try {
          var v: BamlBridge_Cffi_V1_BamlTyList?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .list(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .list(v)
          }
        }()
        case 5: try {
          var v: BamlBridge_Cffi_V1_BamlTyMap?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .map(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .map(v)
          }
        }()
        case 6: try {
          var v: BamlBridge_Cffi_V1_BamlTyOptional?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .optional(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .optional(v)
          }
        }()
        case 7: try {
          var v: BamlBridge_Cffi_V1_BamlTyUnion?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .union(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .union(v)
          }
        }()
        case 8: try {
          var v: BamlBridge_Cffi_V1_BamlTyLiteral?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .literal(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .literal(v)
          }
        }()
        case 9: try {
          var v: BamlBridge_Cffi_V1_BamlTyTypeAlias?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .typeAlias(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .typeAlias(v)
          }
        }()
        case 10: try {
          var v: BamlBridge_Cffi_V1_BamlTyUnknown?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .unknown(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .unknown(v)
          }
        }()
        case 11: try {
          var v: BamlBridge_Cffi_V1_BamlTyMedia?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .media(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .media(v)
          }
        }()
        case 12: try {
          var v: BamlBridge_Cffi_V1_BamlTyInterface?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .interface(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .interface(v)
          }
        }()
        case 13: try {
          var v: BamlBridge_Cffi_V1_BamlTyEnumVariant?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .enumVariant(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .enumVariant(v)
          }
        }()
        case 14: try {
          var v: BamlBridge_Cffi_V1_BamlTyFunction?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .function(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .function(v)
          }
        }()
        case 15: try {
          var v: BamlBridge_Cffi_V1_BamlTyFuture?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .future(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .future(v)
          }
        }()
        case 17: try {
          var v: BamlBridge_Cffi_V1_BamlTyMetaType?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .metaType(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .metaType(v)
          }
        }()
        case 18: try {
          var v: BamlBridge_Cffi_V1_BamlTyResource?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .resource(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .resource(v)
          }
        }()
        case 19: try {
          var v: BamlBridge_Cffi_V1_BamlTyPromptAst?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .promptAst(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .promptAst(v)
          }
        }()
        case 22: try {
          var v: BamlBridge_Cffi_V1_BamlTyTypeVar?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .typeVar(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .typeVar(v)
          }
        }()
        case 23: try {
          var v: BamlBridge_Cffi_V1_BamlTyAssociatedTypeProjection?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .associatedTypeProjection(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .associatedTypeProjection(v)
          }
        }()
        case 24: try {
          var v: BamlBridge_Cffi_V1_BamlTyNever?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .never(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .never(v)
          }
        }()
        case 25: try {
          var v: BamlBridge_Cffi_V1_BamlTyTuple?
          var hadOneofValue = false
          if let current = _storage._ty {
            hadOneofValue = true
            if case .tuple(let m) = current {v = m}
          }
          try decoder.decodeSingularMessageField(value: &v)
          if let v = v {
            if hadOneofValue {try decoder.handleConflictingOneOf()}
            _storage._ty = .tuple(v)
          }
        }()
        default: break
        }
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try withExtendedLifetime(_storage) { (_storage: _StorageClass) in
      switch _storage._ty {
      case .primitive?: try {
        guard case .primitive(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
      }()
      case .classTy?: try {
        guard case .classTy(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
      }()
      case .enum?: try {
        guard case .enum(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 3)
      }()
      case .list?: try {
        guard case .list(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 4)
      }()
      case .map?: try {
        guard case .map(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 5)
      }()
      case .optional?: try {
        guard case .optional(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 6)
      }()
      case .union?: try {
        guard case .union(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 7)
      }()
      case .literal?: try {
        guard case .literal(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 8)
      }()
      case .typeAlias?: try {
        guard case .typeAlias(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 9)
      }()
      case .unknown?: try {
        guard case .unknown(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 10)
      }()
      case .media?: try {
        guard case .media(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 11)
      }()
      case .interface?: try {
        guard case .interface(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 12)
      }()
      case .enumVariant?: try {
        guard case .enumVariant(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 13)
      }()
      case .function?: try {
        guard case .function(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 14)
      }()
      case .future?: try {
        guard case .future(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 15)
      }()
      case .metaType?: try {
        guard case .metaType(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 17)
      }()
      case .resource?: try {
        guard case .resource(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 18)
      }()
      case .promptAst?: try {
        guard case .promptAst(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 19)
      }()
      case .typeVar?: try {
        guard case .typeVar(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 22)
      }()
      case .associatedTypeProjection?: try {
        guard case .associatedTypeProjection(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 23)
      }()
      case .never?: try {
        guard case .never(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 24)
      }()
      case .tuple?: try {
        guard case .tuple(let v)? = _storage._ty else { preconditionFailure() }
        try visitor.visitSingularMessageField(value: v, fieldNumber: 25)
      }()
      case nil: break
      }
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTy, rhs: BamlBridge_Cffi_V1_BamlTy) -> Bool {
    if lhs._storage !== rhs._storage {
      let storagesAreEqual: Bool = withExtendedLifetime((lhs._storage, rhs._storage)) { (_args: (_StorageClass, _StorageClass)) in
        let _storage = _args.0
        let rhs_storage = _args.1
        if _storage._ty != rhs_storage._ty {return false}
        return true
      }
      if !storagesAreEqual {return false}
    }
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyPrimitive: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyPrimitive"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}kind\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularEnumField(value: &self.kind) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if self.kind != .bamlTyPrimitiveUnspecified {
      try visitor.visitSingularEnumField(value: self.kind, fieldNumber: 1)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyPrimitive, rhs: BamlBridge_Cffi_V1_BamlTyPrimitive) -> Bool {
    if lhs.kind != rhs.kind {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyClass: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyClass"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}name\0\u{3}type_args\0\u{1}live\0\u{3}anonymous_label\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .name(v)
        }
      }()
      case 2: try { try decoder.decodeRepeatedMessageField(value: &self.typeArgs) }()
      case 3: try {
        var v: UInt64?
        try decoder.decodeSingularUInt64Field(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .live(v)
        }
      }()
      case 4: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .anonymousLabel(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try { if case .name(let v)? = self.head {
      try visitor.visitSingularStringField(value: v, fieldNumber: 1)
    } }()
    if !self.typeArgs.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.typeArgs, fieldNumber: 2)
    }
    switch self.head {
    case .live?: try {
      guard case .live(let v)? = self.head else { preconditionFailure() }
      try visitor.visitSingularUInt64Field(value: v, fieldNumber: 3)
    }()
    case .anonymousLabel?: try {
      guard case .anonymousLabel(let v)? = self.head else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 4)
    }()
    default: break
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyClass, rhs: BamlBridge_Cffi_V1_BamlTyClass) -> Bool {
    if lhs.head != rhs.head {return false}
    if lhs.typeArgs != rhs.typeArgs {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyTypeAlias: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyTypeAlias"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}name\0\u{3}type_args\0\u{1}live\0\u{3}anonymous_label\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .name(v)
        }
      }()
      case 2: try { try decoder.decodeRepeatedMessageField(value: &self.typeArgs) }()
      case 3: try {
        var v: UInt64?
        try decoder.decodeSingularUInt64Field(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .live(v)
        }
      }()
      case 4: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .anonymousLabel(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try { if case .name(let v)? = self.head {
      try visitor.visitSingularStringField(value: v, fieldNumber: 1)
    } }()
    if !self.typeArgs.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.typeArgs, fieldNumber: 2)
    }
    switch self.head {
    case .live?: try {
      guard case .live(let v)? = self.head else { preconditionFailure() }
      try visitor.visitSingularUInt64Field(value: v, fieldNumber: 3)
    }()
    case .anonymousLabel?: try {
      guard case .anonymousLabel(let v)? = self.head else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 4)
    }()
    default: break
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyTypeAlias, rhs: BamlBridge_Cffi_V1_BamlTyTypeAlias) -> Bool {
    if lhs.head != rhs.head {return false}
    if lhs.typeArgs != rhs.typeArgs {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyEnum: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyEnum"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}name\0\u{1}live\0\u{3}anonymous_label\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .name(v)
        }
      }()
      case 2: try {
        var v: UInt64?
        try decoder.decodeSingularUInt64Field(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .live(v)
        }
      }()
      case 3: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .anonymousLabel(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    switch self.head {
    case .name?: try {
      guard case .name(let v)? = self.head else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 1)
    }()
    case .live?: try {
      guard case .live(let v)? = self.head else { preconditionFailure() }
      try visitor.visitSingularUInt64Field(value: v, fieldNumber: 2)
    }()
    case .anonymousLabel?: try {
      guard case .anonymousLabel(let v)? = self.head else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 3)
    }()
    case nil: break
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyEnum, rhs: BamlBridge_Cffi_V1_BamlTyEnum) -> Bool {
    if lhs.head != rhs.head {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyList: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyList"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}item\0")

  fileprivate class _StorageClass {
    var _item: BamlBridge_Cffi_V1_BamlTy? = nil

      static nonisolated(unsafe) let defaultInstance = _StorageClass()

    private init() {}

    init(copying source: _StorageClass) {
      _item = source._item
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
        case 1: try { try decoder.decodeSingularMessageField(value: &_storage._item) }()
        default: break
        }
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try withExtendedLifetime(_storage) { (_storage: _StorageClass) in
      try { if let v = _storage._item {
        try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
      } }()
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyList, rhs: BamlBridge_Cffi_V1_BamlTyList) -> Bool {
    if lhs._storage !== rhs._storage {
      let storagesAreEqual: Bool = withExtendedLifetime((lhs._storage, rhs._storage)) { (_args: (_StorageClass, _StorageClass)) in
        let _storage = _args.0
        let rhs_storage = _args.1
        if _storage._item != rhs_storage._item {return false}
        return true
      }
      if !storagesAreEqual {return false}
    }
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyMap: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyMap"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}key\0\u{1}value\0")

  fileprivate class _StorageClass {
    var _key: BamlBridge_Cffi_V1_BamlTy? = nil
    var _value: BamlBridge_Cffi_V1_BamlTy? = nil

      static nonisolated(unsafe) let defaultInstance = _StorageClass()

    private init() {}

    init(copying source: _StorageClass) {
      _key = source._key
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
        case 1: try { try decoder.decodeSingularMessageField(value: &_storage._key) }()
        case 2: try { try decoder.decodeSingularMessageField(value: &_storage._value) }()
        default: break
        }
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try withExtendedLifetime(_storage) { (_storage: _StorageClass) in
      try { if let v = _storage._key {
        try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
      } }()
      try { if let v = _storage._value {
        try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
      } }()
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyMap, rhs: BamlBridge_Cffi_V1_BamlTyMap) -> Bool {
    if lhs._storage !== rhs._storage {
      let storagesAreEqual: Bool = withExtendedLifetime((lhs._storage, rhs._storage)) { (_args: (_StorageClass, _StorageClass)) in
        let _storage = _args.0
        let rhs_storage = _args.1
        if _storage._key != rhs_storage._key {return false}
        if _storage._value != rhs_storage._value {return false}
        return true
      }
      if !storagesAreEqual {return false}
    }
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyOptional: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyOptional"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}inner\0")

  fileprivate class _StorageClass {
    var _inner: BamlBridge_Cffi_V1_BamlTy? = nil

      static nonisolated(unsafe) let defaultInstance = _StorageClass()

    private init() {}

    init(copying source: _StorageClass) {
      _inner = source._inner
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
        case 1: try { try decoder.decodeSingularMessageField(value: &_storage._inner) }()
        default: break
        }
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try withExtendedLifetime(_storage) { (_storage: _StorageClass) in
      try { if let v = _storage._inner {
        try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
      } }()
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyOptional, rhs: BamlBridge_Cffi_V1_BamlTyOptional) -> Bool {
    if lhs._storage !== rhs._storage {
      let storagesAreEqual: Bool = withExtendedLifetime((lhs._storage, rhs._storage)) { (_args: (_StorageClass, _StorageClass)) in
        let _storage = _args.0
        let rhs_storage = _args.1
        if _storage._inner != rhs_storage._inner {return false}
        return true
      }
      if !storagesAreEqual {return false}
    }
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyUnion: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyUnion"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}options\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeRepeatedMessageField(value: &self.options) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.options.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.options, fieldNumber: 1)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyUnion, rhs: BamlBridge_Cffi_V1_BamlTyUnion) -> Bool {
    if lhs.options != rhs.options {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyTuple: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyTuple"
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

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyTuple, rhs: BamlBridge_Cffi_V1_BamlTyTuple) -> Bool {
    if lhs.items != rhs.items {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyUnknown: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyUnknown"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap()

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while try decoder.nextFieldNumber() != nil {}
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyUnknown, rhs: BamlBridge_Cffi_V1_BamlTyUnknown) -> Bool {
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyLiteral: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyLiteral"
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

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyLiteral, rhs: BamlBridge_Cffi_V1_BamlTyLiteral) -> Bool {
    if lhs.literal != rhs.literal {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyMedia: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyMedia"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}kind\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularEnumField(value: &self.kind) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if self.kind != .unspecified {
      try visitor.visitSingularEnumField(value: self.kind, fieldNumber: 1)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyMedia, rhs: BamlBridge_Cffi_V1_BamlTyMedia) -> Bool {
    if lhs.kind != rhs.kind {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyInterface: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyInterface"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}name\0\u{3}type_args\0\u{1}bindings\0\u{1}live\0\u{3}anonymous_label\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .name(v)
        }
      }()
      case 2: try { try decoder.decodeRepeatedMessageField(value: &self.typeArgs) }()
      case 3: try { try decoder.decodeRepeatedMessageField(value: &self.bindings) }()
      case 4: try {
        var v: UInt64?
        try decoder.decodeSingularUInt64Field(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .live(v)
        }
      }()
      case 5: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .anonymousLabel(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try { if case .name(let v)? = self.head {
      try visitor.visitSingularStringField(value: v, fieldNumber: 1)
    } }()
    if !self.typeArgs.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.typeArgs, fieldNumber: 2)
    }
    if !self.bindings.isEmpty {
      try visitor.visitRepeatedMessageField(value: self.bindings, fieldNumber: 3)
    }
    switch self.head {
    case .live?: try {
      guard case .live(let v)? = self.head else { preconditionFailure() }
      try visitor.visitSingularUInt64Field(value: v, fieldNumber: 4)
    }()
    case .anonymousLabel?: try {
      guard case .anonymousLabel(let v)? = self.head else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 5)
    }()
    default: break
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyInterface, rhs: BamlBridge_Cffi_V1_BamlTyInterface) -> Bool {
    if lhs.head != rhs.head {return false}
    if lhs.typeArgs != rhs.typeArgs {return false}
    if lhs.bindings != rhs.bindings {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyAssociatedBinding: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyAssociatedBinding"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}name\0\u{1}ty\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularStringField(value: &self.name) }()
      case 2: try { try decoder.decodeSingularMessageField(value: &self._ty) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.name.isEmpty {
      try visitor.visitSingularStringField(value: self.name, fieldNumber: 1)
    }
    try { if let v = self._ty {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
    } }()
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyAssociatedBinding, rhs: BamlBridge_Cffi_V1_BamlTyAssociatedBinding) -> Bool {
    if lhs.name != rhs.name {return false}
    if lhs._ty != rhs._ty {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyEnumVariant: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyEnumVariant"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}name\0\u{1}variant\0\u{1}live\0\u{3}anonymous_label\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .name(v)
        }
      }()
      case 2: try { try decoder.decodeSingularStringField(value: &self.variant) }()
      case 3: try {
        var v: UInt64?
        try decoder.decodeSingularUInt64Field(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .live(v)
        }
      }()
      case 4: try {
        var v: String?
        try decoder.decodeSingularStringField(value: &v)
        if let v = v {
          if self.head != nil {try decoder.handleConflictingOneOf()}
          self.head = .anonymousLabel(v)
        }
      }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try { if case .name(let v)? = self.head {
      try visitor.visitSingularStringField(value: v, fieldNumber: 1)
    } }()
    if !self.variant.isEmpty {
      try visitor.visitSingularStringField(value: self.variant, fieldNumber: 2)
    }
    switch self.head {
    case .live?: try {
      guard case .live(let v)? = self.head else { preconditionFailure() }
      try visitor.visitSingularUInt64Field(value: v, fieldNumber: 3)
    }()
    case .anonymousLabel?: try {
      guard case .anonymousLabel(let v)? = self.head else { preconditionFailure() }
      try visitor.visitSingularStringField(value: v, fieldNumber: 4)
    }()
    default: break
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyEnumVariant, rhs: BamlBridge_Cffi_V1_BamlTyEnumVariant) -> Bool {
    if lhs.head != rhs.head {return false}
    if lhs.variant != rhs.variant {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyFunctionParam: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyFunctionParam"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}name\0\u{1}ty\0\u{1}mode\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularStringField(value: &self._name) }()
      case 2: try { try decoder.decodeSingularMessageField(value: &self._ty) }()
      case 3: try { try decoder.decodeSingularEnumField(value: &self.mode) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try { if let v = self._name {
      try visitor.visitSingularStringField(value: v, fieldNumber: 1)
    } }()
    try { if let v = self._ty {
      try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
    } }()
    if self.mode != .unspecified {
      try visitor.visitSingularEnumField(value: self.mode, fieldNumber: 3)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyFunctionParam, rhs: BamlBridge_Cffi_V1_BamlTyFunctionParam) -> Bool {
    if lhs._name != rhs._name {return false}
    if lhs._ty != rhs._ty {return false}
    if lhs.mode != rhs.mode {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyFunction: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyFunction"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{3}generic_params\0\u{2}\u{2}params\0\u{1}ret\0\u{1}throws\0\u{c}\u{2}\u{1}")

  fileprivate class _StorageClass {
    var _genericParams: [String] = []
    var _params: [BamlBridge_Cffi_V1_BamlTyFunctionParam] = []
    var _ret: BamlBridge_Cffi_V1_BamlTy? = nil
    var _throws: BamlBridge_Cffi_V1_BamlTy? = nil

      static nonisolated(unsafe) let defaultInstance = _StorageClass()

    private init() {}

    init(copying source: _StorageClass) {
      _genericParams = source._genericParams
      _params = source._params
      _ret = source._ret
      _throws = source._throws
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
        case 1: try { try decoder.decodeRepeatedStringField(value: &_storage._genericParams) }()
        case 3: try { try decoder.decodeRepeatedMessageField(value: &_storage._params) }()
        case 4: try { try decoder.decodeSingularMessageField(value: &_storage._ret) }()
        case 5: try { try decoder.decodeSingularMessageField(value: &_storage._throws) }()
        default: break
        }
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try withExtendedLifetime(_storage) { (_storage: _StorageClass) in
      if !_storage._genericParams.isEmpty {
        try visitor.visitRepeatedStringField(value: _storage._genericParams, fieldNumber: 1)
      }
      if !_storage._params.isEmpty {
        try visitor.visitRepeatedMessageField(value: _storage._params, fieldNumber: 3)
      }
      try { if let v = _storage._ret {
        try visitor.visitSingularMessageField(value: v, fieldNumber: 4)
      } }()
      try { if let v = _storage._throws {
        try visitor.visitSingularMessageField(value: v, fieldNumber: 5)
      } }()
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyFunction, rhs: BamlBridge_Cffi_V1_BamlTyFunction) -> Bool {
    if lhs._storage !== rhs._storage {
      let storagesAreEqual: Bool = withExtendedLifetime((lhs._storage, rhs._storage)) { (_args: (_StorageClass, _StorageClass)) in
        let _storage = _args.0
        let rhs_storage = _args.1
        if _storage._genericParams != rhs_storage._genericParams {return false}
        if _storage._params != rhs_storage._params {return false}
        if _storage._ret != rhs_storage._ret {return false}
        if _storage._throws != rhs_storage._throws {return false}
        return true
      }
      if !storagesAreEqual {return false}
    }
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyFuture: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyFuture"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}value\0\u{1}error\0")

  fileprivate class _StorageClass {
    var _value: BamlBridge_Cffi_V1_BamlTy? = nil
    var _error: BamlBridge_Cffi_V1_BamlTy? = nil

      static nonisolated(unsafe) let defaultInstance = _StorageClass()

    private init() {}

    init(copying source: _StorageClass) {
      _value = source._value
      _error = source._error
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
        case 1: try { try decoder.decodeSingularMessageField(value: &_storage._value) }()
        case 2: try { try decoder.decodeSingularMessageField(value: &_storage._error) }()
        default: break
        }
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try withExtendedLifetime(_storage) { (_storage: _StorageClass) in
      try { if let v = _storage._value {
        try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
      } }()
      try { if let v = _storage._error {
        try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
      } }()
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyFuture, rhs: BamlBridge_Cffi_V1_BamlTyFuture) -> Bool {
    if lhs._storage !== rhs._storage {
      let storagesAreEqual: Bool = withExtendedLifetime((lhs._storage, rhs._storage)) { (_args: (_StorageClass, _StorageClass)) in
        let _storage = _args.0
        let rhs_storage = _args.1
        if _storage._value != rhs_storage._value {return false}
        if _storage._error != rhs_storage._error {return false}
        return true
      }
      if !storagesAreEqual {return false}
    }
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyMetaType: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyMetaType"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap()

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while try decoder.nextFieldNumber() != nil {}
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyMetaType, rhs: BamlBridge_Cffi_V1_BamlTyMetaType) -> Bool {
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyResource: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyResource"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap()

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while try decoder.nextFieldNumber() != nil {}
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyResource, rhs: BamlBridge_Cffi_V1_BamlTyResource) -> Bool {
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyPromptAst: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyPromptAst"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap()

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while try decoder.nextFieldNumber() != nil {}
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyPromptAst, rhs: BamlBridge_Cffi_V1_BamlTyPromptAst) -> Bool {
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyTypeVar: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyTypeVar"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}name\0\u{1}index\0")

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while let fieldNumber = try decoder.nextFieldNumber() {
      switch fieldNumber {
      case 1: try { try decoder.decodeSingularStringField(value: &self.name) }()
      case 2: try { try decoder.decodeSingularUInt32Field(value: &self.index) }()
      default: break
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    if !self.name.isEmpty {
      try visitor.visitSingularStringField(value: self.name, fieldNumber: 1)
    }
    if self.index != 0 {
      try visitor.visitSingularUInt32Field(value: self.index, fieldNumber: 2)
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyTypeVar, rhs: BamlBridge_Cffi_V1_BamlTyTypeVar) -> Bool {
    if lhs.name != rhs.name {return false}
    if lhs.index != rhs.index {return false}
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyAssociatedTypeProjection: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyAssociatedTypeProjection"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap(bytecode: "\0\u{1}base\0\u{1}interface\0\u{1}member\0")

  fileprivate class _StorageClass {
    var _base: BamlBridge_Cffi_V1_BamlTy? = nil
    var _interface: BamlBridge_Cffi_V1_BamlTy? = nil
    var _member: String = String()

      static nonisolated(unsafe) let defaultInstance = _StorageClass()

    private init() {}

    init(copying source: _StorageClass) {
      _base = source._base
      _interface = source._interface
      _member = source._member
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
        case 1: try { try decoder.decodeSingularMessageField(value: &_storage._base) }()
        case 2: try { try decoder.decodeSingularMessageField(value: &_storage._interface) }()
        case 3: try { try decoder.decodeSingularStringField(value: &_storage._member) }()
        default: break
        }
      }
    }
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try withExtendedLifetime(_storage) { (_storage: _StorageClass) in
      try { if let v = _storage._base {
        try visitor.visitSingularMessageField(value: v, fieldNumber: 1)
      } }()
      try { if let v = _storage._interface {
        try visitor.visitSingularMessageField(value: v, fieldNumber: 2)
      } }()
      if !_storage._member.isEmpty {
        try visitor.visitSingularStringField(value: _storage._member, fieldNumber: 3)
      }
    }
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyAssociatedTypeProjection, rhs: BamlBridge_Cffi_V1_BamlTyAssociatedTypeProjection) -> Bool {
    if lhs._storage !== rhs._storage {
      let storagesAreEqual: Bool = withExtendedLifetime((lhs._storage, rhs._storage)) { (_args: (_StorageClass, _StorageClass)) in
        let _storage = _args.0
        let rhs_storage = _args.1
        if _storage._base != rhs_storage._base {return false}
        if _storage._interface != rhs_storage._interface {return false}
        if _storage._member != rhs_storage._member {return false}
        return true
      }
      if !storagesAreEqual {return false}
    }
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}

nonisolated extension BamlBridge_Cffi_V1_BamlTyNever: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase, SwiftProtobuf._ProtoNameProviding {
  static let protoMessageName: String = _protobuf_package + ".BamlTyNever"
  static let _protobuf_nameMap = SwiftProtobuf._NameMap()

  mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
    while try decoder.nextFieldNumber() != nil {}
  }

  func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
    try unknownFields.traverse(visitor: &visitor)
  }

  static func ==(lhs: BamlBridge_Cffi_V1_BamlTyNever, rhs: BamlBridge_Cffi_V1_BamlTyNever) -> Bool {
    if lhs.unknownFields != rhs.unknownFields {return false}
    return true
  }
}
