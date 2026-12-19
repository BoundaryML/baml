import CBamlBridge
import Foundation

public struct BamlOutboundValue: Sendable {
    let raw: BamlBridge_Cffi_V1_BamlOutboundValue

    init(_ raw: BamlBridge_Cffi_V1_BamlOutboundValue) {
        self.raw = raw
    }

    var normalized: BamlBridge_Cffi_V1_BamlOutboundValue {
        var current = raw
        while case .unionVariantValue(let variant) = current.value {
            current = variant.value
        }
        return current
    }

    public func unionSelectedArm() -> String? {
        guard case .unionVariantValue(let variant) = raw.value else { return nil }
        let name = variant.valueOptionName
        return name.isEmpty ? nil : name
    }

    public func unionSelectedType() throws -> BamlTypeDescriptor? {
        guard case .unionVariantValue(let variant) = raw.value,
              variant.hasSelectedOptionIndex
        else { return nil }
        guard variant.hasSelfType,
              case .union(let union)? = variant.selfType.ty
        else {
            throw BamlDecodeError.typeMismatch(
                expected: "union self_type",
                got: "indexed union without a union self_type"
            )
        }
        let selected = Int(variant.selectedOptionIndex)
        guard union.options.indices.contains(selected) else {
            throw BamlDecodeError.typeMismatch(
                expected: "union option in self_type",
                got: "union option index \(selected)"
            )
        }
        var selectedType = union.options[selected]
        while case .optional(let optional)? = selectedType.ty, optional.hasInner {
            selectedType = optional.inner
        }
        return BamlTypeDescriptor(selectedType)
    }

    public func wireClassFQN() -> String? {
        if case .classValue(let cls) = normalized.value {
            return cls.name
        }
        return nil
    }

    public func carriedTupleType() -> BamlTypeDescriptor? {
        guard case .tupleValue(let tuple) = normalized.value, tuple.hasTupleType else {
            return nil
        }
        return BamlTypeDescriptor(tuple.tupleType)
    }
}

public enum BamlDecodeError: Error, CustomStringConvertible {
    case typeMismatch(expected: String, got: String)
    case unsupported(String)

    public var description: String {
        switch self {
        case .typeMismatch(let expected, let got):
            return "BAML decode: expected \(expected), got wire value \(got)"
        case .unsupported(let what):
            return "BAML decode: \(what) is not supported yet"
        }
    }
}

public protocol BamlDecodable {
    static func _bamlDecode(_ value: BamlOutboundValue) throws -> Self

    static func _bamlDecode(_ value: BamlOutboundValue, as slot: BamlSlot<Self>) throws -> Self

    static var _bamlArmIdentity: String? { get }

    static var _bamlDecodeType: BamlTypeDescriptor? { get }

    static func _bamlDecodeSelects(_ selected: BamlTypeDescriptor) -> Bool
}

extension BamlDecodable {
    public static func _bamlDecode(_ value: BamlOutboundValue, as _: BamlSlot<Self>) throws -> Self {
        try _bamlDecode(value)
    }

    public static var _bamlArmIdentity: String? { nil }
    public static var _bamlDecodeType: BamlTypeDescriptor? {
        (Self.self as? any BamlTyped.Type)?._bamlStatedType
    }

    public static func _bamlDecodeSelects(_ selected: BamlTypeDescriptor) -> Bool {
        _bamlDecodeType == selected
    }
}

extension BamlSlot {
    public func _bamlSelects(_ selected: BamlTypeDescriptor) -> Bool {
        node.selects(selected)
    }
}

extension BamlSlotNode {
    func selects(_ selected: BamlTypeDescriptor) -> Bool {
        if type == selected { return true }
        guard case .leaf = shape, case .union(let merged)? = type.raw.ty else {
            return false
        }
        return merged.options.contains(selected.raw)
    }
}

private func selectsScalar(
    _ selected: BamlTypeDescriptor,
    _ own: BamlTypeDescriptor,
    literal matches: (BamlBridge_Cffi_V1_BamlTyLiteral.OneOf_Literal) -> Bool
) -> Bool {
    if selected == own { return true }
    guard case .literal(let literal)? = selected.raw.ty, let value = literal.literal else {
        return false
    }
    return matches(value)
}

func wireArmName(_ v: BamlBridge_Cffi_V1_BamlOutboundValue) -> String {
    guard let value = v.value else { return "null (absent oneof)" }
    switch value {
    case .nullValue: return "null"
    case .stringValue: return "string"
    case .intValue: return "int"
    case .floatValue: return "float"
    case .boolValue: return "bool"
    case .classValue(let c): return "class \(c.name)"
    case .enumValue(let e): return "enum \(e.name)"
    case .literalValue: return "literal"
    case .listValue: return "list"
    case .tupleValue: return "tuple"
    case .mapValue: return "map"
    case .unionVariantValue: return "union variant"
    case .handleValue: return "handle"
    case .mediaValue: return "media"
    case .promptAstValue: return "prompt ast"
    case .uint8ArrayValue: return "uint8array"
    case .bigintValue: return "bigint"
    case .tyValue: return "type reference"
    }
}

enum BamlWireHead {
    case name
    case live(UInt64)
    case anonymousLabel
}

func forEachHead(_ ty: BamlBridge_Cffi_V1_BamlTy, _ body: (BamlWireHead) -> Void) {
    func visit(_ ty: BamlBridge_Cffi_V1_BamlTy) {
        guard let arm = ty.ty else { return }
        switch arm {
        case .classTy(let cls):
            switch cls.head {
            case .name?: body(.name)
            case .live(let key)?: body(.live(key))
            case .anonymousLabel?: body(.anonymousLabel)
            case nil: break
            }
            cls.typeArgs.forEach(visit)
        case .enum(let enumType):
            switch enumType.head {
            case .name?: body(.name)
            case .live(let key)?: body(.live(key))
            case .anonymousLabel?: body(.anonymousLabel)
            case nil: break
            }
        case .typeAlias(let alias):
            switch alias.head {
            case .name?: body(.name)
            case .live(let key)?: body(.live(key))
            case .anonymousLabel?: body(.anonymousLabel)
            case nil: break
            }
            alias.typeArgs.forEach(visit)
        case .interface(let interface):
            switch interface.head {
            case .name?: body(.name)
            case .live(let key)?: body(.live(key))
            case .anonymousLabel?: body(.anonymousLabel)
            case nil: break
            }
            interface.typeArgs.forEach(visit)
            interface.bindings.forEach { visit($0.ty) }
        case .enumVariant(let variant):
            switch variant.head {
            case .name?: body(.name)
            case .live(let key)?: body(.live(key))
            case .anonymousLabel?: body(.anonymousLabel)
            case nil: break
            }
        case .list(let list): visit(list.item)
        case .tuple(let tuple): tuple.items.forEach(visit)
        case .map(let map): visit(map.key); visit(map.value)
        case .optional(let optional): visit(optional.inner)
        case .union(let union): union.options.forEach(visit)
        case .function(let function):
            function.params.forEach { visit($0.ty) }
            visit(function.ret)
            visit(function.throws)
        case .future(let future): visit(future.value); visit(future.error)
        case .associatedTypeProjection(let projection):
            visit(projection.base)
            visit(projection.interface)
        case .primitive, .literal, .unknown, .media, .metaType,
            .resource, .promptAst, .typeVar, .never:
            break
        }
    }
    visit(ty)
}

func liveKeys(_ ty: BamlBridge_Cffi_V1_BamlTy) -> [UInt64] {
    var keys: [UInt64] = []
    forEachHead(ty) { head in
        switch head {
        case .live(let key): keys.append(key)
        case .name, .anonymousLabel: break
        }
    }
    return keys
}

enum EngineRow {
    case handle(UInt64)
    case pin(UInt64)
    case typeValue(UInt64)
}

func engineRows(_ value: BamlBridge_Cffi_V1_BamlOutboundValue) -> [EngineRow] {
    var rows: [EngineRow] = []
    func visit(_ value: BamlBridge_Cffi_V1_BamlOutboundValue) {
        switch value.value {
        case .handleValue(let handle):
            switch BamlHandle.keySpace(of: handle.handleType) {
            case .engine: rows.append(.handle(handle.key))
            case .host: if handle.pin != 0 { rows.append(.pin(handle.pin)) }
            }
        case .tyValue(let ty): rows.append(contentsOf: liveKeys(ty).map(EngineRow.typeValue))
        case .listValue(let list): list.items.forEach(visit)
        case .tupleValue(let tuple): tuple.items.forEach(visit)
        case .mapValue(let map): for entry in map.entries { visit(entry.value) }
        case .classValue(let cls): for field in cls.fields { visit(field.value) }
        case .unionVariantValue(let variant): visit(variant.value)
        case nil, .nullValue, .stringValue, .intValue, .floatValue, .boolValue, .bigintValue,
            .uint8ArrayValue, .mediaValue, .promptAstValue, .literalValue, .enumValue:
            break
        }
    }
    visit(value)
    return rows
}

func releaseUnownedRows(_ value: BamlBridge_Cffi_V1_BamlOutboundValue) {
    for row in engineRows(value) {
        switch row {
        case .handle: break
        case .pin(let key), .typeValue(let key): _ = BamlApi.handleRelease(key)
        }
    }
}

func releaseEngineHandles(_ value: BamlBridge_Cffi_V1_BamlOutboundValue) {
    for row in engineRows(value) {
        if case .handle(let key) = row { _ = BamlApi.handleRelease(key) }
    }
}

extension Int: BamlDecodable {
    public static func _bamlDecodeSelects(_ selected: BamlTypeDescriptor) -> Bool {
        selectsScalar(selected, .int) { if case .intValue = $0 { true } else { false } }
    }

    public static var _bamlArmIdentity: String? { "int" }

    public static func _bamlDecode(_ value: BamlOutboundValue) throws -> Int {
        let raw = value.normalized
        switch raw.value {
        case .intValue(let i):
            return Int(i)
        case .bigintValue(let hex):
            guard let parsed = parseHexBigintFittingInt(hex) else {
                throw BamlDecodeError.typeMismatch(expected: "Int", got: "bigint \(hex)")
            }
            return parsed
        case .literalValue(let lit):
            if case .intValue(let i) = lit.literal { return Int(i) }
            throw BamlDecodeError.typeMismatch(expected: "Int", got: wireArmName(raw))
        default:
            throw BamlDecodeError.typeMismatch(expected: "Int", got: wireArmName(raw))
        }
    }
}

extension BamlBigInt: BamlDecodable {
    public static func _bamlDecodeSelects(_ selected: BamlTypeDescriptor) -> Bool {
        selectsScalar(selected, .bigint) { if case .bigintValue = $0 { true } else { false } }
    }

    public static var _bamlArmIdentity: String? { "bigint" }

    public static func _bamlDecode(_ value: BamlOutboundValue) throws -> BamlBigInt {
        let raw = value.normalized
        let hexadecimal: String
        switch raw.value {
        case .bigintValue(let bigint):
            hexadecimal = bigint
        case .literalValue(let literal):
            guard case .bigintValue(let bigint) = literal.literal else {
                throw BamlDecodeError.typeMismatch(expected: "BamlBigInt", got: wireArmName(raw))
            }
            hexadecimal = bigint
        default:
            throw BamlDecodeError.typeMismatch(expected: "BamlBigInt", got: wireArmName(raw))
        }
        do {
            return try BamlBigInt(hexadecimal: hexadecimal)
        } catch {
            throw BamlDecodeError.typeMismatch(expected: "canonical bigint", got: "bigint \(hexadecimal)")
        }
    }
}

extension Double: BamlDecodable {
    public static var _bamlArmIdentity: String? { "float" }

    public static func _bamlDecode(_ value: BamlOutboundValue) throws -> Double {
        let raw = value.normalized
        if case .floatValue(let f) = raw.value { return f }
        throw BamlDecodeError.typeMismatch(expected: "Double", got: wireArmName(raw))
    }
}

extension Bool: BamlDecodable {
    public static func _bamlDecodeSelects(_ selected: BamlTypeDescriptor) -> Bool {
        selectsScalar(selected, .bool) { if case .boolValue = $0 { true } else { false } }
    }

    public static var _bamlArmIdentity: String? { "bool" }

    public static func _bamlDecode(_ value: BamlOutboundValue) throws -> Bool {
        let raw = value.normalized
        switch raw.value {
        case .boolValue(let b): return b
        case .literalValue(let lit):
            if case .boolValue(let b) = lit.literal { return b }
            throw BamlDecodeError.typeMismatch(expected: "Bool", got: wireArmName(raw))
        default:
            throw BamlDecodeError.typeMismatch(expected: "Bool", got: wireArmName(raw))
        }
    }
}

extension String: BamlDecodable {
    public static func _bamlDecodeSelects(_ selected: BamlTypeDescriptor) -> Bool {
        selectsScalar(selected, .string) { if case .stringValue = $0 { true } else { false } }
    }

    public static var _bamlArmIdentity: String? { "string" }

    public static func _bamlDecode(_ value: BamlOutboundValue) throws -> String {
        let raw = value.normalized
        switch raw.value {
        case .stringValue(let s): return s
        case .literalValue(let lit):
            if case .stringValue(let s) = lit.literal { return s }
            throw BamlDecodeError.typeMismatch(expected: "String", got: wireArmName(raw))
        default:
            throw BamlDecodeError.typeMismatch(expected: "String", got: wireArmName(raw))
        }
    }
}

extension Data: BamlDecodable {
    public static var _bamlArmIdentity: String? { "uint8array" }

    public static func _bamlDecode(_ value: BamlOutboundValue) throws -> Data {
        let raw = value.normalized
        if case .uint8ArrayValue(let d) = raw.value { return d }
        throw BamlDecodeError.typeMismatch(expected: "Data", got: wireArmName(raw))
    }
}

extension BamlNull: BamlDecodable {
    public static func _bamlDecode(_ value: BamlOutboundValue) throws -> BamlNull {
        let raw = value.normalized
        switch raw.value {
        case nil, .nullValue: return BamlNull()
        default:
            throw BamlDecodeError.typeMismatch(expected: "BamlNull", got: wireArmName(raw))
        }
    }
}

extension Optional: BamlDecodable where Wrapped: BamlDecodable {
    public static func _bamlDecode(_ value: BamlOutboundValue) throws -> Wrapped? {
        try decodeOptional(value) { try Wrapped._bamlDecode($0) }
    }

    public static func _bamlDecode(_ value: BamlOutboundValue, as slot: BamlSlot<Wrapped?>) throws -> Wrapped? {
        guard case .optional(let wrapped) = slot.node.shape else { slot.node.mismatch("an optional") }
        return try decodeOptional(value) { try Wrapped._bamlDecode($0, as: BamlSlot(wrapped)) }
    }
}

func decodeOptional<Wrapped>(
    _ value: BamlOutboundValue,
    _ wrapped: (BamlOutboundValue) throws -> Wrapped
) throws -> Wrapped? {
    switch value.normalized.value {
    case nil, .nullValue: return nil
    default: return try wrapped(value)
    }
}

extension Array: BamlDecodable where Element: BamlDecodable {
    public static func _bamlDecode(_ value: BamlOutboundValue) throws -> [Element] {
        try listItems(value).map { try Element._bamlDecode(BamlOutboundValue($0)) }
    }

    public static func _bamlDecode(_ value: BamlOutboundValue, as slot: BamlSlot<[Element]>) throws -> [Element] {
        guard case .list(let item) = slot.node.shape else { slot.node.mismatch("a list") }
        let itemSlot = BamlSlot<Element>(item)
        return try listItems(value).map { try Element._bamlDecode(BamlOutboundValue($0), as: itemSlot) }
    }
}

func listItems(_ value: BamlOutboundValue) throws -> [BamlBridge_Cffi_V1_BamlOutboundValue] {
    let raw = value.normalized
    guard case .listValue(let list) = raw.value else {
        throw BamlDecodeError.typeMismatch(expected: "Array", got: wireArmName(raw))
    }
    return list.items
}

extension Dictionary: BamlDecodable where Key == String, Value: BamlDecodable {
    public static func _bamlDecode(_ value: BamlOutboundValue) throws -> [String: Value] {
        try decodeMap(value) { try Value._bamlDecode($0) }
    }

    public static func _bamlDecode(_ value: BamlOutboundValue, as slot: BamlSlot<[String: Value]>) throws -> [String: Value] {
        guard case .map(let valueNode) = slot.node.shape else { slot.node.mismatch("a map") }
        let valueSlot = BamlSlot<Value>(valueNode)
        return try decodeMap(value) { try Value._bamlDecode($0, as: valueSlot) }
    }
}

func decodeMap<Value>(
    _ value: BamlOutboundValue,
    _ entry: (BamlOutboundValue) throws -> Value
) throws -> [String: Value] {
    let raw = value.normalized
    guard case .mapValue(let mapValue) = raw.value else {
        throw BamlDecodeError.typeMismatch(expected: "Dictionary", got: wireArmName(raw))
    }
    var out: [String: Value] = [:]
    for item in mapValue.entries {
        out[item.key] = try entry(BamlOutboundValue(item.value))
    }
    return out
}

func tupleItems(_ value: BamlOutboundValue, arity: Int) throws -> [BamlBridge_Cffi_V1_BamlOutboundValue] {
    let raw = value.normalized
    guard case .tupleValue(let tuple) = raw.value else {
        throw BamlDecodeError.typeMismatch(expected: "a tuple of \(arity) slots", got: wireArmName(raw))
    }
    guard tuple.items.count == arity else {
        throw BamlDecodeError.typeMismatch(
            expected: "a tuple of \(arity) slots",
            got: "tuple of \(tuple.items.count) slots"
        )
    }
    return tuple.items
}

func decodeOwn<Value>(_ value: BamlOutboundValue, as _: Value.Type) throws -> Value {
    guard let decodable = Value.self as? any BamlDecodable.Type else {
        throw BamlDecodeError.unsupported("decoding \(Value.self) without its declared type")
    }
    func decode<D: BamlDecodable>(_: D.Type) throws -> Value { try D._bamlDecode(value) as! Value }
    return try decode(decodable)
}

public struct BamlClassFields: Sendable {
    let fields: [String: BamlBridge_Cffi_V1_BamlOutboundValue]

    public func _baml<T: BamlDecodable>(_ name: String) throws -> T {
        try T._bamlDecode(field(name))
    }

    public func _baml<T>(_ name: String, as slot: BamlSlot<T>) throws -> T {
        try slot._bamlDecode(field(name))
    }

    private func field(_ name: String) -> BamlOutboundValue {
        BamlOutboundValue(fields[name] ?? BamlBridge_Cffi_V1_BamlOutboundValue())
    }
}

extension BamlOutboundValue {
    public func classFields() throws -> BamlClassFields {
        let raw = normalized
        guard case .classValue(let cls) = raw.value else {
            throw BamlDecodeError.typeMismatch(expected: "class", got: wireArmName(raw))
        }
        var out: [String: BamlBridge_Cffi_V1_BamlOutboundValue] = [:]
        for entry in cls.fields {
            out[entry.key] = entry.value
        }
        return BamlClassFields(fields: out)
    }

    public func enumVariant() throws -> String {
        let raw = normalized
        guard case .enumValue(let e) = raw.value else {
            throw BamlDecodeError.typeMismatch(expected: "enum", got: wireArmName(raw))
        }
        return e.value
    }
}

extension BamlIndirect: BamlDecodable where Value: BamlDecodable {
    public static func _bamlDecode(_ value: BamlOutboundValue) throws -> BamlIndirect<Value> {
        BamlIndirect(wrappedValue: try Value._bamlDecode(value))
    }
}

private func parseHexBigintFittingInt(_ hex: String) -> Int? {
    let negative = hex.hasPrefix("-")
    let digits = negative ? String(hex.dropFirst()) : hex
    guard let magnitude = UInt64(digits, radix: 16) else { return nil }
    if negative {
        guard magnitude <= UInt64(Int.max) + 1 else { return nil }
        return magnitude == UInt64(Int.max) + 1 ? Int.min : -Int(magnitude)
    }
    guard magnitude <= UInt64(Int.max) else { return nil }
    return Int(magnitude)
}

func unwrapEnvelope(_ data: Data) throws -> BamlOutboundValue {
    let envelope = try BamlBridge_Cffi_V1_BamlOutboundResult(serializedBytes: data)
    switch envelope.result {
    case nil:
        return BamlOutboundValue(BamlBridge_Cffi_V1_BamlOutboundValue())
    case .ok(let value):
        releaseUnownedRows(value)
        return BamlOutboundValue(value)
    case .error(let error):
        let original = rehydrateHostError(error.value)
        releaseUnownedRows(error.value)
        if let original { throw original }
        throw bamlError(from: error.value, trace: error.trace)
    case .panic(let panic):
        releaseUnownedRows(panic.value)
        if panic.isExitPanic {
            exit(Int32(truncatingIfNeeded: panic.exitCode))
        }
        let (message, className) = describeThrownValue(panic.value)
        throw BamlPanic(
            message: message,
            className: className,
            bamlTrace: panic.trace,
            payload: BamlOutboundValue(panic.value)
        )
    }
}

func bamlError(
    from value: BamlBridge_Cffi_V1_BamlOutboundValue,
    trace: [String]
) -> BamlError {
    let (message, className) = describeThrownValue(value)
    return BamlError(
        message: message,
        className: className,
        bamlTrace: trace,
        payload: BamlOutboundValue(value)
    )
}

private func describeThrownValue(
    _ value: BamlBridge_Cffi_V1_BamlOutboundValue
) -> (message: String, className: String?) {
    var current = value
    while case .unionVariantValue(let variant) = current.value {
        current = variant.value
    }
    switch current.value {
    case .classValue(let cls):
        let fields = cls.fields
            .map { entry in "\(entry.key): \(scalarPreview(entry.value))" }
            .joined(separator: ", ")
        return ("\(cls.name) { \(fields) }", cls.name)
    case .stringValue(let s):
        return (s, nil)
    default:
        return (wireArmName(current), nil)
    }
}

private func scalarPreview(_ value: BamlBridge_Cffi_V1_BamlOutboundValue) -> String {
    switch value.value {
    case .stringValue(let s): return "\"\(s)\""
    case .intValue(let i): return String(i)
    case .floatValue(let f): return String(f)
    case .boolValue(let b): return String(b)
    case nil, .nullValue: return "null"
    default: return "<\(wireArmName(value))>"
    }
}
