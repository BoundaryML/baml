import CBamlBridge
import Foundation

public struct BamlNull: Equatable, Hashable, Sendable {
    public init() {}
}

public struct BamlInboundValue: Sendable {
    private final class Box: Sendable {
        let raw: BamlBridge_Cffi_V1_InboundValue

        init(_ raw: BamlBridge_Cffi_V1_InboundValue) {
            self.raw = raw
        }
    }

    private let box: Box

    var raw: BamlBridge_Cffi_V1_InboundValue { box.raw }

    init(_ raw: BamlBridge_Cffi_V1_InboundValue = .init()) {
        box = Box(raw)
    }
}

public struct BamlTypeDescriptor: @unchecked Sendable, Equatable {
    var raw: BamlBridge_Cffi_V1_BamlTy

    init(_ raw: BamlBridge_Cffi_V1_BamlTy) {
        self.raw = raw
    }

    public static func == (lhs: BamlTypeDescriptor, rhs: BamlTypeDescriptor) -> Bool {
        lhs.raw == rhs.raw
    }

    private static func primitive(
        _ kind: BamlBridge_Cffi_V1_BamlTyPrimitiveKind
    ) -> BamlTypeDescriptor {
        var primitive = BamlBridge_Cffi_V1_BamlTyPrimitive()
        primitive.kind = kind
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.primitive = primitive
        return BamlTypeDescriptor(ty)
    }

    public static var string: BamlTypeDescriptor { primitive(.bamlTyPrimitiveString) }
    public static var int: BamlTypeDescriptor { primitive(.bamlTyPrimitiveInt) }
    public static var bigint: BamlTypeDescriptor { primitive(.bamlTyPrimitiveBigint) }
    public static var float: BamlTypeDescriptor { primitive(.bamlTyPrimitiveFloat) }
    public static var bool: BamlTypeDescriptor { primitive(.bamlTyPrimitiveBool) }
    public static var null: BamlTypeDescriptor { primitive(.bamlTyPrimitiveNull) }
    public static var bytes: BamlTypeDescriptor { primitive(.bamlTyPrimitiveBytes) }

    public static var unknown: BamlTypeDescriptor {
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.unknown = BamlBridge_Cffi_V1_BamlTyUnknown()
        return BamlTypeDescriptor(ty)
    }

    public static var never: BamlTypeDescriptor {
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.never = BamlBridge_Cffi_V1_BamlTyNever()
        return BamlTypeDescriptor(ty)
    }

    public static func function(
        params: [BamlFunctionParamDescriptor],
        returns: BamlTypeDescriptor,
        throws throwsType: BamlTypeDescriptor
    ) -> BamlTypeDescriptor {
        var function = BamlBridge_Cffi_V1_BamlTyFunction()
        function.params = params.map { param in
            var wire = BamlBridge_Cffi_V1_BamlTyFunctionParam()
            if let name = param.name {
                wire.name = name
            }
            wire.ty = param.type.raw
            wire.mode = param.optional ? .optional : .required
            return wire
        }
        function.ret = returns.raw
        function.throws = throwsType.raw
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.function = function
        return BamlTypeDescriptor(ty)
    }

    public static var prompt: BamlTypeDescriptor {
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.promptAst = BamlBridge_Cffi_V1_BamlTyPromptAst()
        return BamlTypeDescriptor(ty)
    }

    public static func list(_ item: BamlTypeDescriptor) -> BamlTypeDescriptor {
        var list = BamlBridge_Cffi_V1_BamlTyList()
        list.item = item.raw
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.list = list
        return BamlTypeDescriptor(ty)
    }

    public static func tuple(_ items: [BamlTypeDescriptor]) -> BamlTypeDescriptor {
        var tuple = BamlBridge_Cffi_V1_BamlTyTuple()
        tuple.items = items.map(\.raw)
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.tuple = tuple
        return BamlTypeDescriptor(ty)
    }

    public static func map(
        key: BamlTypeDescriptor,
        value: BamlTypeDescriptor
    ) -> BamlTypeDescriptor {
        var map = BamlBridge_Cffi_V1_BamlTyMap()
        map.key = key.raw
        map.value = value.raw
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.map = map
        return BamlTypeDescriptor(ty)
    }

    public static func optional(_ inner: BamlTypeDescriptor) -> BamlTypeDescriptor {
        var optional = BamlBridge_Cffi_V1_BamlTyOptional()
        optional.inner = inner.raw
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.optional = optional
        return BamlTypeDescriptor(ty)
    }

    public static func union(_ options: [BamlTypeDescriptor]) -> BamlTypeDescriptor {
        var union = BamlBridge_Cffi_V1_BamlTyUnion()
        union.options = options.map(\.raw)
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.union = union
        return BamlTypeDescriptor(ty)
    }

    public static func classType(
        _ fqn: String,
        typeArguments: [BamlTypeDescriptor] = []
    ) -> BamlTypeDescriptor {
        var cls = BamlBridge_Cffi_V1_BamlTyClass()
        cls.name = fqn
        cls.typeArgs = typeArguments.map(\.raw)
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.classTy = cls
        return BamlTypeDescriptor(ty)
    }

    public static func enumType(_ fqn: String) -> BamlTypeDescriptor {
        var enumType = BamlBridge_Cffi_V1_BamlTyEnum()
        enumType.name = fqn
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.enum = enumType
        return BamlTypeDescriptor(ty)
    }

    public static func typeAlias(_ fqn: String) -> BamlTypeDescriptor {
        var alias = BamlBridge_Cffi_V1_BamlTyTypeAlias()
        alias.name = fqn
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.typeAlias = alias
        return BamlTypeDescriptor(ty)
    }

    public static func media(_ kind: BamlMedia.Kind) -> BamlTypeDescriptor {
        var media = BamlBridge_Cffi_V1_BamlTyMedia()
        switch kind {
        case .image: media.kind = .image
        case .audio: media.kind = .audio
        case .video: media.kind = .video
        case .pdf: media.kind = .pdf
        }
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.media = media
        return BamlTypeDescriptor(ty)
    }

    public static var anyMedia: BamlTypeDescriptor {
        var media = BamlBridge_Cffi_V1_BamlTyMedia()
        media.kind = .generic
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.media = media
        return BamlTypeDescriptor(ty)
    }

    public static var hostValue: BamlTypeDescriptor {
        classType("baml.host.Value")
    }

    private static func literal(
        _ value: BamlBridge_Cffi_V1_BamlTyLiteral.OneOf_Literal
    ) -> BamlTypeDescriptor {
        var literal = BamlBridge_Cffi_V1_BamlTyLiteral()
        literal.literal = value
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.literal = literal
        return BamlTypeDescriptor(ty)
    }

    public static func literal(_ value: String) -> BamlTypeDescriptor {
        literal(.stringValue(value))
    }

    public static func literal(_ value: Int) -> BamlTypeDescriptor {
        literal(.intValue(Int64(value)))
    }

    public static func literal(_ value: Bool) -> BamlTypeDescriptor {
        literal(.boolValue(value))
    }

    public static func literal(bigint decimal: String) -> BamlTypeDescriptor {
        literal(.bigintValue(decimal))
    }
}

public struct BamlFunctionParamDescriptor: Sendable {
    public let name: String?
    public let type: BamlTypeDescriptor
    public let optional: Bool

    public init(name: String? = nil, type: BamlTypeDescriptor, optional: Bool = false) {
        self.name = name
        self.type = type
        self.optional = optional
    }
}

public struct BamlSlot<Value>: @unchecked Sendable {
    let node: BamlSlotNode

    init(_ node: BamlSlotNode) {
        self.node = node
    }

    public var type: BamlTypeDescriptor { node.type }

}

struct BamlSlotNode: @unchecked Sendable {
    let type: BamlTypeDescriptor
    let shape: Shape
    let codec: BamlSlotCodec?

    init(type: BamlTypeDescriptor, shape: Shape, codec: BamlSlotCodec? = nil) {
        self.type = type
        self.shape = shape
        self.codec = codec
    }

    indirect enum Shape {
        case leaf
        case list(item: BamlSlotNode)
        case map(value: BamlSlotNode)
        case classType(arguments: [BamlSlotNode])
        case optional(wrapped: BamlSlotNode)
        case union(arms: [BamlSlotNode])
        case tuple(items: [BamlSlotNode])
    }

    func mismatch(_ expected: String) -> Never {
        preconditionFailure("BamlSlot for \(expected) has shape \(shape)")
    }
}

final class BamlSlotCodec {
    let encode: (Any) throws -> BamlInboundValue
    let decode: (BamlOutboundValue) throws -> Any
    let equal: (Any, Any) -> Bool

    init(
        encode: @escaping (Any) throws -> BamlInboundValue,
        decode: @escaping (BamlOutboundValue) throws -> Any,
        equal: @escaping (Any, Any) -> Bool
    ) {
        self.encode = encode
        self.decode = decode
        self.equal = equal
    }
}

extension BamlSlot {
    public func _bamlEncode(_ value: Value) throws -> BamlInboundValue {
        if let codec = node.codec { return try codec.encode(value) }
        guard let encodable = Value.self as? any BamlEncodable.Type else {
            node.mismatch("a \(Value.self) that is BamlEncodable")
        }
        func encode<E: BamlEncodable>(_: E.Type) throws -> BamlInboundValue {
            try (value as! E)._bamlEncode(as: BamlSlot<E>(node))
        }
        return try encode(encodable)
    }

    public func _bamlDecode(_ value: BamlOutboundValue) throws -> Value {
        if let codec = node.codec { return try codec.decode(value) as! Value }
        guard let decodable = Value.self as? any BamlDecodable.Type else {
            node.mismatch("a \(Value.self) that is BamlDecodable")
        }
        func decode<D: BamlDecodable>(_: D.Type) throws -> Value {
            try D._bamlDecode(value, as: BamlSlot<D>(node)) as! Value
        }
        return try decode(decodable)
    }

    public func _bamlEqual(_ lhs: Value, _ rhs: Value) -> Bool {
        if let codec = node.codec { return codec.equal(lhs, rhs) }
        guard let equatable = Value.self as? any Equatable.Type else {
            node.mismatch("a \(Value.self) that is Equatable")
        }
        func equal<E: Equatable>(_: E.Type) -> Bool { (lhs as! E) == (rhs as! E) }
        return equal(equatable)
    }
}

public protocol BamlLeafEncodable: BamlEncodable {}

extension BamlSlot where Value: BamlLeafEncodable {
    public static func _leaf(_ type: BamlTypeDescriptor) -> BamlSlot<Value> {
        BamlSlot(BamlSlotNode(type: type, shape: .leaf))
    }

    public static func oneOf(_ members: BamlSlot<Value>...) -> BamlSlot<Value> {
        precondition(!members.isEmpty, "BamlSlot.oneOf needs at least one member")
        return _leaf(BamlSlots.unionType(members.map(\.node)))
    }
}

public protocol BamlReceivedCallable: BamlDecodable {}

extension BamlSlot where Value: BamlReceivedCallable {
    public static func _callable(_ type: BamlTypeDescriptor) -> BamlSlot<Value> {
        BamlSlot(BamlSlotNode(type: type, shape: .leaf))
    }
}

extension BamlSlot where Value == String {
    public static func literal(_ value: String) -> BamlSlot<String> { _leaf(.literal(value)) }
}

extension BamlSlot where Value == Int {
    public static func literal(_ value: Int) -> BamlSlot<Int> { _leaf(.literal(value)) }
}

extension BamlSlot where Value == Bool {
    public static func literal(_ value: Bool) -> BamlSlot<Bool> { _leaf(.literal(value)) }
}

extension BamlSlot where Value == BamlBigInt {
    public static func literal(bigint decimal: String) -> BamlSlot<BamlBigInt> {
        _leaf(.literal(bigint: decimal))
    }
}

extension BamlSlot {
    public static func _classType<each Argument>(
        _ fqn: String,
        _ arguments: repeat BamlSlot<each Argument>
    ) -> BamlSlot<Value> {
        var nodes: [BamlSlotNode] = []
        for argument in repeat each arguments {
            nodes.append(argument.node)
        }
        return BamlSlot(BamlSlotNode(
            type: .classType(fqn, typeArguments: nodes.map(\.type)),
            shape: .classType(arguments: nodes)
        ))
    }

    public func _classArgument<Argument>(
        _ index: Int,
        as _: Argument.Type = Argument.self
    ) -> BamlSlot<Argument> {
        guard case .classType(let arguments) = node.shape, arguments.indices.contains(index) else {
            node.mismatch("type argument \(index) of a class")
        }
        return BamlSlot<Argument>(arguments[index])
    }
}

public enum BamlSlots {
    public static func list<Element>(_ item: BamlSlot<Element>) -> BamlSlot<[Element]> {
        let type = BamlTypeDescriptor.list(item.type)
        let codec = item.node.codec.map { _ in
            BamlSlotCodec(
                encode: { try BamlInboundValue.listNode($0 as! [Element], stating: type, item._bamlEncode) },
                decode: { try listItems($0).map { try item._bamlDecode(BamlOutboundValue($0)) } },
                equal: { lhs, rhs in
                    let lhs = lhs as! [Element], rhs = rhs as! [Element]
                    return lhs.count == rhs.count && zip(lhs, rhs).allSatisfy(item._bamlEqual)
                }
            )
        }
        return BamlSlot(BamlSlotNode(type: type, shape: .list(item: item.node), codec: codec))
    }

    public static func map<Value>(_ value: BamlSlot<Value>) -> BamlSlot<[String: Value]> {
        let type = BamlTypeDescriptor.map(key: .string, value: value.type)
        let codec = value.node.codec.map { _ in
            BamlSlotCodec(
                encode: { try BamlInboundValue.mapNode($0 as! [String: Value], stating: type, value._bamlEncode) },
                decode: { try decodeMap($0, value._bamlDecode) },
                equal: { lhs, rhs in
                    let lhs = lhs as! [String: Value], rhs = rhs as! [String: Value]
                    return lhs.count == rhs.count && lhs.allSatisfy { key, item in
                        rhs[key].map { value._bamlEqual(item, $0) } ?? false
                    }
                }
            )
        }
        return BamlSlot(BamlSlotNode(type: type, shape: .map(value: value.node), codec: codec))
    }

    public static func optional<Wrapped>(_ wrapped: BamlSlot<Wrapped>) -> BamlSlot<Wrapped?> {
        BamlSlot(BamlSlotNode(
            type: .optional(wrapped.type),
            shape: .optional(wrapped: wrapped.node),
            codec: optionalCodec(wrapped)
        ))
    }

    public static func nullable<Wrapped>(_ wrapped: BamlSlot<Wrapped>) -> BamlSlot<Wrapped?> {
        BamlSlot(BamlSlotNode(
            type: wrapped.type,
            shape: .optional(wrapped: wrapped.node),
            codec: optionalCodec(wrapped)
        ))
    }

    private static func optionalCodec<Wrapped>(_ wrapped: BamlSlot<Wrapped>) -> BamlSlotCodec? {
        wrapped.node.codec.map { _ in
            BamlSlotCodec(
                encode: { value in
                    guard let value = value as! Wrapped? else { return BamlInboundValue() }
                    return try wrapped._bamlEncode(value)
                },
                decode: { try decodeOptional($0, wrapped._bamlDecode) as Any },
                equal: { lhs, rhs in
                    switch (lhs as! Wrapped?, rhs as! Wrapped?) {
                    case (nil, nil): return true
                    case (let lhs?, let rhs?): return wrapped._bamlEqual(lhs, rhs)
                    default: return false
                    }
                }
            )
        }
    }

    static func unionType(_ arms: [BamlSlotNode]) -> BamlTypeDescriptor {
        var options: [BamlBridge_Cffi_V1_BamlTy] = []
        for arm in arms {
            if case .union(let nested)? = arm.type.raw.ty {
                options.append(contentsOf: nested.options)
            } else {
                options.append(arm.type.raw)
            }
        }
        var union = BamlBridge_Cffi_V1_BamlTyUnion()
        union.options = options
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.union = union
        return BamlTypeDescriptor(ty)
    }

    static func union<Value>(
        _ nodes: [BamlSlotNode],
        arms: () -> [BamlUnionArm],
        split: @escaping (Value) -> (Int, Any),
        join: @escaping (Int, Any) -> Value
    ) -> BamlSlot<Value> {
        let codec = nodes.contains { $0.codec != nil }
            ? unionCodec(arms(), split: split, join: join)
            : nil
        return BamlSlot(BamlSlotNode(type: unionType(nodes), shape: .union(arms: nodes), codec: codec))
    }
}

extension BamlSlot {
    func unionArm<Arm>(_ index: Int, as _: Arm.Type = Arm.self) -> BamlSlot<Arm> {
        guard case .union(let arms) = node.shape, arms.indices.contains(index) else {
            node.mismatch("arm \(index) of a union")
        }
        return BamlSlot<Arm>(arms[index])
    }
}

public protocol BamlEncodable {
    func _bamlEncode(as slot: BamlSlot<Self>) throws -> BamlInboundValue
}

enum BamlValueNesting {
    static let maxDepth = BamlWireDepth.limit / 2

    private static let depthKey: pthread_key_t = {
        var key = pthread_key_t()
        let status = pthread_key_create(&key, nil)
        precondition(status == 0, "pthread_key_create failed with status \(status)")
        return key
    }()

    private static var depth: Int {
        get { Int(bitPattern: pthread_getspecific(depthKey)) }
        set { pthread_setspecific(depthKey, UnsafeRawPointer(bitPattern: newValue)) }
    }

    static func enter() throws {
        let level = depth + 1
        guard level <= maxDepth else {
            throw BamlError.invalidArgument(
                "the value nests lists, maps and classes more than \(maxDepth) deep, deeper than "
                    + "the boundary's \(BamlWireDepth.limit) nested wire messages can carry"
            )
        }
        depth = level
    }

    static func leave() {
        assert(depth > 0, "BamlValueNesting.leave() without a matching enter()")
        depth -= 1
    }
}

enum BamlWireDepth {
    static let limit = 100
    static let argumentDepth = 2
    static let resultDepth = 1

    static func refusal(of value: BamlBridge_Cffi_V1_InboundValue, below enclosing: Int) -> String? {
        let depth = enclosing + inbound(value)
        guard depth > limit else { return nil }
        return "the value nests \(depth) wire messages deep where it is sent, "
            + "more than the boundary's \(limit) nested wire messages can carry"
    }

    static func inbound(_ value: BamlBridge_Cffi_V1_InboundValue) -> Int {
        let statement = value.hasValueType ? 1 + ty(value.valueType) : 0
        let payload: Int
        switch value.value {
        case nil, .stringValue, .intValue, .floatValue, .boolValue, .uint8ArrayValue, .bigintValue,
            .jsNumberValue:
            payload = 0
        case .enumValue, .handle:
            payload = 1
        case .listValue(let list):
            payload = 1 + (list.values.map { 1 + inbound($0) }.max() ?? 0)
        case .mapValue(let map):
            payload = 1 + (map.entries.map { 1 + entry($0) }.max() ?? 0)
        case .classValue(let cls):
            payload = 1 + (cls.fields.map { 1 + entry($0) }.max() ?? 0)
        case .tyValue(let type):
            payload = 1 + ty(type)
        case .mediaValue(let value):
            payload = 1 + media(value)
        case .promptAstValue(let prompt):
            payload = 1 + self.prompt(prompt)
        }
        return max(statement, payload)
    }

    private static func entry(_ entry: BamlBridge_Cffi_V1_InboundMapEntry) -> Int {
        let key: Int
        switch entry.key {
        case .enumKey?: key = 1
        case .stringKey?, .intKey?, .boolKey?, nil: key = 0
        }
        return max(entry.hasValue ? 1 + inbound(entry.value) : 0, key)
    }

    static func ty(_ type: BamlBridge_Cffi_V1_BamlTy) -> Int {
        func nested(_ type: BamlBridge_Cffi_V1_BamlTy) -> Int { 1 + ty(type) }
        func deepest(_ types: [BamlBridge_Cffi_V1_BamlTy]) -> Int { types.map(nested).max() ?? 0 }
        guard let arm = type.ty else { return 0 }
        switch arm {
        case .primitive, .enum, .literal, .unknown, .media, .enumVariant, .metaType,
            .resource, .promptAst, .typeVar, .never:
            return 1
        case .classTy(let cls):
            return 1 + deepest(cls.typeArgs)
        case .typeAlias(let alias):
            return 1 + deepest(alias.typeArgs)
        case .list(let list):
            return 1 + (list.hasItem ? nested(list.item) : 0)
        case .map(let map):
            return 1 + max(map.hasKey ? nested(map.key) : 0, map.hasValue ? nested(map.value) : 0)
        case .optional(let optional):
            return 1 + (optional.hasInner ? nested(optional.inner) : 0)
        case .union(let union):
            return 1 + deepest(union.options)
        case .tuple(let tuple):
            return 1 + deepest(tuple.items)
        case .interface(let interface):
            let bindings = interface.bindings.map { 1 + ($0.hasTy ? nested($0.ty) : 0) }.max() ?? 0
            return 1 + max(deepest(interface.typeArgs), bindings)
        case .function(let function):
            let params = function.params.map { 1 + ($0.hasTy ? nested($0.ty) : 0) }.max() ?? 0
            return 1 + max(
                params,
                function.hasRet ? nested(function.ret) : 0,
                function.hasThrows ? nested(function.throws) : 0
            )
        case .future(let future):
            return 1 + max(future.hasValue ? nested(future.value) : 0, future.hasError ? nested(future.error) : 0)
        case .associatedTypeProjection(let projection):
            return 1 + max(
                projection.hasBase ? nested(projection.base) : 0,
                projection.hasInterface ? nested(projection.interface) : 0
            )
        }
    }

    private static func media(_ media: BamlBridge_Cffi_V1_BamlValueMedia) -> Int {
        switch media.value {
        case nil, .url, .base64: return 0
        case .fileContent: return 1
        }
    }

    private static func prompt(_ prompt: BamlBridge_Cffi_V1_BamlValuePromptAst) -> Int {
        switch prompt.value {
        case nil: return 0
        case .simple(let simple): return 1 + self.simple(simple)
        case .message(let message): return 1 + (message.hasContent ? 1 + simple(message.content) : 0)
        case .multiple(let multiple): return 1 + (multiple.items.map { 1 + self.prompt($0) }.max() ?? 0)
        }
    }

    private static func simple(_ simple: BamlBridge_Cffi_V1_BamlValuePromptAstSimple) -> Int {
        switch simple.value {
        case nil, .string: return 0
        case .media(let media): return 1 + self.media(media)
        case .multiple(let multiple): return 1 + (multiple.items.map { 1 + self.simple($0) }.max() ?? 0)
        }
    }
}

extension BamlBridge_Cffi_V1_InboundMapEntry {
    init(_ entry: (key: String, value: BamlInboundValue)) {
        self.init()
        stringKey = entry.key
        value = entry.value.raw
    }
}

func releaseInbound(_ value: BamlBridge_Cffi_V1_InboundValue) {
    switch value.value {
    case .handle(let handle):
        switch BamlHandle.keySpace(of: handle.handleType) {
        case .engine: _ = BamlApi.handleRelease(handle.key)
        case .host: HostCallableRegistry.shared.release(handle.key, count: 1)
        }
    case .classValue(let cls): for field in cls.fields { releaseInbound(field.value) }
    case .listValue(let list): for item in list.values { releaseInbound(item) }
    case .mapValue(let map): for entry in map.entries { releaseInbound(entry.value) }
    case nil, .stringValue, .intValue, .floatValue, .boolValue, .enumValue, .uint8ArrayValue,
        .bigintValue, .tyValue, .mediaValue, .promptAstValue, .jsNumberValue:
        break
    }
}

public protocol BamlTyped: BamlEncodable {
    static var _bamlSlot: BamlSlot<Self> { get }

    static var _bamlOptionalSlot: BamlSlot<Self?> { get }
}

extension BamlSlot where Value: BamlTyped {
    public static var own: BamlSlot<Value> { Value._bamlSlot }
}

extension BamlTyped {
    public static var _bamlOptionalSlot: BamlSlot<Self?> { BamlSlots.optional(_bamlSlot) }

    public static var _bamlStatedType: BamlTypeDescriptor { _bamlSlot.type }

    public func _bamlEncode() throws -> BamlInboundValue {
        try _bamlEncode(as: Self._bamlSlot)
    }
}

public typealias BamlCodableValue = BamlTyped & BamlDecodable & Equatable & Sendable

extension Int: BamlTyped, BamlLeafEncodable {
    public static var _bamlSlot: BamlSlot<Int> { ._leaf(.int) }

    public func _bamlEncode(as _: BamlSlot<Int>) -> BamlInboundValue {
        var v = BamlBridge_Cffi_V1_InboundValue()
        v.intValue = Int64(self)
        return BamlInboundValue(v)
    }
}

extension BamlBigInt: BamlTyped, BamlLeafEncodable {
    public static var _bamlSlot: BamlSlot<BamlBigInt> { ._leaf(.bigint) }

    public func _bamlEncode(as _: BamlSlot<BamlBigInt>) -> BamlInboundValue {
        var value = BamlBridge_Cffi_V1_InboundValue()
        value.bigintValue = hexadecimal
        return BamlInboundValue(value)
    }
}

extension Double: BamlTyped, BamlLeafEncodable {
    public static var _bamlSlot: BamlSlot<Double> { ._leaf(.float) }

    public func _bamlEncode(as _: BamlSlot<Double>) -> BamlInboundValue {
        var v = BamlBridge_Cffi_V1_InboundValue()
        v.floatValue = self
        return BamlInboundValue(v)
    }
}

extension Bool: BamlTyped, BamlLeafEncodable {
    public static var _bamlSlot: BamlSlot<Bool> { ._leaf(.bool) }

    public func _bamlEncode(as _: BamlSlot<Bool>) -> BamlInboundValue {
        var v = BamlBridge_Cffi_V1_InboundValue()
        v.boolValue = self
        return BamlInboundValue(v)
    }
}

extension String: BamlTyped, BamlLeafEncodable {
    public static var _bamlSlot: BamlSlot<String> { ._leaf(.string) }

    public func _bamlEncode(as _: BamlSlot<String>) -> BamlInboundValue {
        var v = BamlBridge_Cffi_V1_InboundValue()
        v.stringValue = self
        return BamlInboundValue(v)
    }
}

extension Data: BamlTyped, BamlLeafEncodable {
    public static var _bamlSlot: BamlSlot<Data> { ._leaf(.bytes) }

    public func _bamlEncode(as _: BamlSlot<Data>) -> BamlInboundValue {
        var v = BamlBridge_Cffi_V1_InboundValue()
        v.uint8ArrayValue = self
        return BamlInboundValue(v)
    }
}

extension BamlNull: BamlTyped, BamlLeafEncodable {
    public static var _bamlSlot: BamlSlot<BamlNull> { ._leaf(.null) }

    public func _bamlEncode(as _: BamlSlot<BamlNull>) -> BamlInboundValue {
        BamlInboundValue()
    }
}

extension Optional: BamlEncodable where Wrapped: BamlEncodable {
    public func _bamlEncode(as slot: BamlSlot<Wrapped?>) throws -> BamlInboundValue {
        guard case .optional(let wrapped) = slot.node.shape else {
            slot.node.mismatch("an optional")
        }
        guard let value = self else { return BamlInboundValue() }
        return try value._bamlEncode(as: BamlSlot(wrapped))
    }
}

extension Optional: BamlTyped where Wrapped: BamlTyped {
    public static var _bamlSlot: BamlSlot<Wrapped?> { Wrapped._bamlOptionalSlot }
}

extension Array: BamlEncodable where Element: BamlEncodable {
    public func _bamlEncode(as slot: BamlSlot<[Element]>) throws -> BamlInboundValue {
        guard case .list(let item) = slot.node.shape else { slot.node.mismatch("a list") }
        let itemSlot = BamlSlot<Element>(item)
        return try .listNode(self, stating: slot.type) { try $0._bamlEncode(as: itemSlot) }
    }
}

extension Array: BamlTyped where Element: BamlTyped {
    public static var _bamlSlot: BamlSlot<[Element]> { BamlSlots.list(Element._bamlSlot) }
}

extension Dictionary: BamlEncodable where Key == String, Value: BamlEncodable {
    public func _bamlEncode(as slot: BamlSlot<[String: Value]>) throws -> BamlInboundValue {
        guard case .map(let value) = slot.node.shape else { slot.node.mismatch("a map") }
        let valueSlot = BamlSlot<Value>(value)
        return try .mapNode(self, stating: slot.type) { try $0._bamlEncode(as: valueSlot) }
    }
}

extension Dictionary: BamlTyped where Key == String, Value: BamlTyped {
    public static var _bamlSlot: BamlSlot<[String: Value]> { BamlSlots.map(Value._bamlSlot) }
}

public struct BamlField {
    let name: String
    let encode: () throws -> BamlInboundValue

    public init<Value>(_ name: String, _ value: Value, as slot: BamlSlot<Value>) {
        self.name = name
        self.encode = { try slot._bamlEncode(value) }
    }

    init(_ name: String, encoded: BamlInboundValue) {
        self.name = name
        self.encode = { encoded }
    }
}

extension BamlInboundValue {
    public static func baml_class(
        _ slot: BamlSlot<some BamlEncodable>,
        _ fields: [BamlField]
    ) throws -> BamlInboundValue {
        guard case .classType = slot.node.shape else { slot.node.mismatch("a class") }
        return try classValue(stating: slot.type, fields)
    }

    static func classValue(stating type: BamlTypeDescriptor, _ fields: [BamlField]) throws -> BamlInboundValue {
        try BamlValueNesting.enter()
        defer { BamlValueNesting.leave() }
        var entries: [(key: String, value: BamlInboundValue)] = []
        entries.reserveCapacity(fields.count)
        do {
            for field in fields {
                entries.append((field.name, try field.encode()))
            }
        } catch {
            for entry in entries { releaseInbound(entry.value.raw) }
            throw error
        }
        return .classNode(entries, stating: type)
    }

    private static func classNode(
        _ fields: [(key: String, value: BamlInboundValue)],
        stating type: BamlTypeDescriptor
    ) -> BamlInboundValue {
        var cls = BamlBridge_Cffi_V1_InboundClassValue()
        cls.fields = fields.map(BamlBridge_Cffi_V1_InboundMapEntry.init)
        var v = BamlBridge_Cffi_V1_InboundValue()
        v.valueType = type.raw
        v.classValue = cls
        return BamlInboundValue(v)
    }

    static func listNode<Element>(
        _ values: [Element],
        stating type: BamlTypeDescriptor,
        _ encode: (Element) throws -> BamlInboundValue
    ) throws -> BamlInboundValue {
        try BamlValueNesting.enter()
        defer { BamlValueNesting.leave() }
        var items: [BamlInboundValue] = []
        items.reserveCapacity(values.count)
        do {
            for value in values {
                items.append(try encode(value))
            }
        } catch {
            for item in items { releaseInbound(item.raw) }
            throw error
        }
        return .listNode(items, stating: type)
    }

    static func mapNode<Value>(
        _ values: [String: Value],
        stating type: BamlTypeDescriptor,
        _ encode: (Value) throws -> BamlInboundValue
    ) throws -> BamlInboundValue {
        try BamlValueNesting.enter()
        defer { BamlValueNesting.leave() }
        var entries: [(key: String, value: BamlInboundValue)] = []
        entries.reserveCapacity(values.count)
        do {
            for (key, value) in values {
                entries.append((key, try encode(value)))
            }
        } catch {
            for entry in entries { releaseInbound(entry.value.raw) }
            throw error
        }
        return .mapNode(entries, stating: type)
    }

    static func listNode(_ items: [BamlInboundValue], stating type: BamlTypeDescriptor) -> BamlInboundValue {
        var list = BamlBridge_Cffi_V1_InboundListValue()
        list.values = items.map(\.raw)
        var v = BamlBridge_Cffi_V1_InboundValue()
        v.listValue = list
        v.valueType = type.raw
        return BamlInboundValue(v)
    }

    static func mapNode(
        _ entries: [(key: String, value: BamlInboundValue)],
        stating type: BamlTypeDescriptor
    ) -> BamlInboundValue {
        var map = BamlBridge_Cffi_V1_InboundMapValue()
        map.entries = entries.map(BamlBridge_Cffi_V1_InboundMapEntry.init)
        var v = BamlBridge_Cffi_V1_InboundValue()
        v.mapValue = map
        v.valueType = type.raw
        return BamlInboundValue(v)
    }

    public static func baml_media(_ data: BamlHandle?) throws -> BamlInboundValue {
        try data?._bamlEncode(as: ._leaf(.unknown)) ?? BamlInboundValue()
    }

    public static func baml_enum(_ fqn: String, _ variant: String) -> BamlInboundValue {
        var e = BamlBridge_Cffi_V1_InboundEnumValue()
        e.name = fqn
        e.value = variant
        var v = BamlBridge_Cffi_V1_InboundValue()
        v.enumValue = e
        return BamlInboundValue(v)
    }
}

public struct BamlArgument {
    let name: String
    let source: Source

    enum Source {
        case value(() throws -> BamlInboundValue)
        case callable(BamlHostCallable?)
    }

    private init(name: String, encode: @escaping () throws -> BamlInboundValue) {
        self.name = name
        self.source = .value(encode)
    }

    public init<Value>(_ name: String, _ value: Value, as slot: BamlSlot<Value>) {
        self.init(name: name) { try slot._bamlEncode(value) }
    }

    public init(_ name: String, _ value: (any BamlTyped)?) {
        self.init(name: name) { try value?._bamlEncode() ?? BamlInboundValue() }
    }

    public init(_ name: String, _ callable: BamlHostCallable?) {
        self.name = name
        self.source = .callable(callable)
    }

    public static func null(_ name: String) -> BamlArgument {
        BamlArgument(name: name) { BamlInboundValue() }
    }

    init(_ name: String, handle: BamlHandle) {
        self.init(name: name) { try handle._bamlEncode(as: ._leaf(.unknown)) }
    }

    func encode() throws -> BamlInboundValue {
        switch source {
        case .value(let encode): return try encode()
        case .callable(let callable): return callable?._bamlEncode() ?? BamlInboundValue()
        }
    }
}

public struct BamlTypeArgument: Sendable {
    let name: String
    let type: BamlTypeDescriptor

    public init(_ name: String, _ type: BamlTypeDescriptor) {
        self.name = name
        self.type = type
    }
}

func encodeCallArgs(
    _ args: [BamlArgument],
    typeArgs: [BamlTypeArgument] = [],
    callId: UInt64,
    callTarget: BamlBridge_Cffi_V1_CallFunctionArgs.OneOf_CallTarget,
    baml: BamlInvocationOptions = .init()
) throws -> Data {
    guard callId != 0 else { throw BamlDecodeError.unsupported("could not allocate invocation") }
    var msg = BamlBridge_Cffi_V1_CallFunctionArgs()
    do {
    msg.callID = callId
    msg.callTarget = callTarget
    msg.invocation.inheritedState = HostInvocationScope.current?.state.key ?? 0
    msg.invocation.hostEnvironment = callId
    if let timeout = baml.timeoutMs {
        guard timeout >= 0 && timeout <= Int64(Int32.max) else { throw BamlDecodeError.unsupported("timeoutMs must be between 0 and 2147483647") }
        var clock: UInt64 = 0
        guard BamlApi.invocationClockNs(callId, &clock) == BAML_CFFI_STATUS_OK.rawValue else { throw BamlDecodeError.unsupported("invalid call allocation") }
        let (deadline, overflow) = clock.addingReportingOverflow(UInt64(timeout) * 1_000_000)
        guard !overflow else { throw BamlDecodeError.unsupported("deadline overflow") }
        msg.invocation.deadlineNs = deadline
    }
    if let trace = baml.trace {
        var buffer = BamlBuffer(); var owner: UInt64 = 0
        guard BamlApi.traceSelection(callId, trace.key, &buffer, &owner) == BAML_CFFI_STATUS_OK.rawValue else { throw BamlDecodeError.unsupported("invalid trace selection") }
        do { msg.invocation.trace = try BamlBridge_Cffi_V1_TraceSelection(serializedBytes: BamlApi.takeBuffer(buffer)) }
        catch { if owner != 0 { _ = BamlApi.handleRelease(owner) }; throw error }
    }
    if let cancel = baml.cancel { msg.invocation.cancel = try cancel().raw }
    for argument in args {
        var entry = BamlBridge_Cffi_V1_InboundMapEntry()
        entry.stringKey = argument.name
        entry.value = try argument.encode().raw
        msg.kwargs.append(entry)
        if let refusal = BamlWireDepth.refusal(of: entry.value, below: BamlWireDepth.argumentDepth) {
            throw BamlError.invalidArgument("argument `\(argument.name)`: \(refusal)")
        }
    }
    msg.typeArgs = typeArgs.map { argument in
        var wire = BamlBridge_Cffi_V1_BamlTyArg()
        wire.typeVar = argument.name
        wire.typeValue = argument.type.raw
        return wire
    }
    return try msg.serializedData()
    } catch {
        if case .reservation(let owner)? = msg.invocation.trace.selection { _ = BamlApi.handleRelease(owner) }
        if msg.invocation.hasCancel { releaseInbound(msg.invocation.cancel) }
        for entry in msg.kwargs { releaseInbound(entry.value) }
        _ = BamlApi.releaseFunctionCall(callId)
        throw error
    }
}
