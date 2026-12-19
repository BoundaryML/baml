import XCTest

@testable import BamlBridge

final class FFISmokeTests: XCTestCase {
    func testNativeVersionNonEmpty() {
        let v = BamlRuntime.nativeVersion()
        XCTAssertFalse(v.isEmpty, "native version() returned an empty buffer")
    }

    func testProtoRoundTrip() throws {
        var value = BamlBridge_Cffi_V1_InboundValue()
        value.intValue = 42
        var entry = BamlBridge_Cffi_V1_InboundMapEntry()
        entry.stringKey = "x"
        entry.value = value
        var args = BamlBridge_Cffi_V1_CallFunctionArgs()
        args.kwargs = [entry]
        args.callID = 7

        let bytes = try args.serializedData()
        let decoded = try BamlBridge_Cffi_V1_CallFunctionArgs(serializedBytes: bytes)
        XCTAssertEqual(decoded.callID, 7)
        XCTAssertEqual(decoded.kwargs.first?.stringKey, "x")
        XCTAssertEqual(decoded.kwargs.first?.value.intValue, 42)
        XCTAssertTrue(decoded.kwargs.first?.value.hasValueType == false)
    }

    func testCallArgsCarryTypeArguments() throws {
        let bytes = try encodeCallArgs(
            [BamlArgument("xs", [Int](), as: BamlSlots.list(BamlSlot<Int>.own))],
            typeArgs: [
                BamlTypeArgument("T", BamlSlot<Int>.own.type),
                BamlTypeArgument("U", .list(.string)),
            ],
            callId: 7,
            callTarget: .functionName("first_or")
        )
        let decoded = try BamlBridge_Cffi_V1_CallFunctionArgs(serializedBytes: bytes)
        XCTAssertEqual(decoded.typeArgs.map(\.typeVar), ["T", "U"])
        XCTAssertEqual(decoded.typeArgs[0].typeValue, BamlTypeDescriptor.int.raw)
        XCTAssertEqual(decoded.typeArgs[1].typeValue, BamlTypeDescriptor.list(.string).raw)
        XCTAssertEqual(decoded.kwargs.first?.value.valueType, BamlTypeDescriptor.list(.int).raw)

        let plain = try BamlBridge_Cffi_V1_CallFunctionArgs(
            serializedBytes: encodeCallArgs([], callId: 7, callTarget: .functionName("f"))
        )
        XCTAssertTrue(plain.typeArgs.isEmpty)
    }

    func testBigIntPreservesArbitraryPrecisionWireValues() throws {
        let value = try BamlBigInt(hexadecimal: "18ee90ff6c373e0ee4e3f0ad2")
        let encoded = try value._bamlEncode().raw
        XCTAssertEqual(encoded.bigintValue, value.hexadecimal)
        XCTAssertFalse(encoded.hasValueType)
        XCTAssertEqual(BamlBigInt._bamlStatedType.raw.primitive.kind, .bamlTyPrimitiveBigint)

        var raw = BamlBridge_Cffi_V1_BamlOutboundValue()
        raw.bigintValue = value.hexadecimal
        XCTAssertEqual(try BamlBigInt._bamlDecode(BamlOutboundValue(raw)), value)
        XCTAssertThrowsError(try BamlBigInt(hexadecimal: "+a"))
        XCTAssertThrowsError(try BamlBigInt(hexadecimal: "00"))
        XCTAssertThrowsError(try BamlBigInt(hexadecimal: "-0"))
        XCTAssertThrowsError(try BamlBigInt(hexadecimal: "A"))
    }

    func testPromptJSONRejectsDuplicateMapKeys() {
        var value = BamlBridge_Cffi_V1_BamlOutboundValue()
        value.stringValue = "value"
        var first = BamlBridge_Cffi_V1_BamlOutboundMapEntry()
        first.key = "duplicate"
        first.value = value
        var second = BamlBridge_Cffi_V1_BamlOutboundMapEntry()
        second.key = "duplicate"
        second.value = value
        var map = BamlBridge_Cffi_V1_BamlValueMap()
        map.entries = [first, second]
        var raw = BamlBridge_Cffi_V1_BamlOutboundValue()
        raw.mapValue = map

        XCTAssertThrowsError(try BamlPromptJSON._bamlDecode(BamlOutboundValue(raw)))
    }

    func testStreamHandleRetainsCarriedClassIdentity() throws {
        var classType = BamlBridge_Cffi_V1_BamlTyClass()
        classType.name = "ai.stream.Stream"
        classType.typeArgs = [BamlTypeDescriptor.string.raw, BamlTypeDescriptor.string.raw]
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.classTy = classType

        var handle = BamlBridge_Cffi_V1_BamlOutboundHandle()
        handle.key = 101
        handle.handleType = .adtTaggedHeapHandle
        handle.ty = ty
        var raw = BamlBridge_Cffi_V1_BamlOutboundValue()
        raw.handleValue = handle

        let stream = try BamlStream<String>._bamlDecode(BamlOutboundValue(raw))
        XCTAssertEqual(stream.bamlClassFQN, "ai.stream.Stream")
        XCTAssertEqual(stream.nextFQN, "ai.stream.Stream.next")
        XCTAssertEqual(stream.finalFQN, "ai.stream.Stream.final")
    }

    func testOpaqueInstanceIsARuntimeValueOfItsClass() throws {
        func outbound(_ fqn: String, _ handleType: BamlBridge_Cffi_V1_BamlHandleType) -> BamlOutboundValue {
            var classType = BamlBridge_Cffi_V1_BamlTyClass()
            classType.name = fqn
            var handle = BamlBridge_Cffi_V1_BamlOutboundHandle()
            handle.key = 103
            handle.handleType = handleType
            handle.ty.classTy = classType
            var raw = BamlBridge_Cffi_V1_BamlOutboundValue()
            raw.handleValue = handle
            return BamlOutboundValue(raw)
        }

        let package = try BamlHandle._bamlDecodeOpaque(
            outbound("reflect.Package", .adtRuntimeValue),
            of: "reflect.Package"
        )
        XCTAssertEqual(package.key, 103)
        XCTAssertThrowsError(try BamlHandle._bamlDecodeOpaque(
            outbound("reflect.CompileArtifact", .adtRuntimeValue),
            of: "reflect.Package"
        ))
        XCTAssertThrowsError(try BamlHandle._bamlDecodeOpaque(
            outbound("reflect.Package", .untaggedBexHeap),
            of: "reflect.Package"
        ))
    }

    func testStreamHandleRequiresCarriedClassIdentity() {
        var handle = BamlBridge_Cffi_V1_BamlOutboundHandle()
        handle.key = 102
        handle.handleType = .adtTaggedHeapHandle
        var raw = BamlBridge_Cffi_V1_BamlOutboundValue()
        raw.handleValue = handle

        XCTAssertThrowsError(
            try BamlStream<String>._bamlDecode(BamlOutboundValue(raw))
        )
    }

    func testEmptyListUnionCarriesSelectedArmType() throws {
        let value: BamlUnion2<[Int], [String]> = .t1([])
        let encoded = try value._bamlEncode().raw

        guard case .list(let listType)? = encoded.valueType.ty else {
            return XCTFail("expected a list value_type")
        }
        XCTAssertEqual(listType.item.primitive.kind, .bamlTyPrimitiveString)
        guard case .listValue(let list)? = encoded.value else {
            return XCTFail("expected a bare list payload")
        }
        XCTAssertTrue(list.values.isEmpty)
    }

    func testContainersStateTheirStaticElementType() throws {
        let list = try [Int]()._bamlEncode().raw
        guard case .list(let listType)? = list.valueType.ty else {
            return XCTFail("expected a list value_type")
        }
        XCTAssertEqual(listType.item.primitive.kind, .bamlTyPrimitiveInt)

        let map = try ["a": "b"]._bamlEncode().raw
        guard case .map(let mapType)? = map.valueType.ty else {
            return XCTFail("expected a map value_type")
        }
        XCTAssertEqual(mapType.key.primitive.kind, .bamlTyPrimitiveString)
        XCTAssertEqual(mapType.value.primitive.kind, .bamlTyPrimitiveString)
    }

    func testClassIdentityUsesNodeLocalValueType() throws {
        let slot = BamlSlot<Box<Int>>.own
        let encoded = try Box(value: 1)._bamlEncode(as: slot).raw

        guard case .classTy(let classType)? = encoded.valueType.ty else {
            return XCTFail("expected a class value_type")
        }
        XCTAssertEqual(classType.name, "user.Box")
        XCTAssertEqual(classType.typeArgs.first?.primitive.kind, .bamlTyPrimitiveInt)
        guard case .classValue(let payload)? = encoded.value else {
            return XCTFail("expected a class payload")
        }
        XCTAssertEqual(payload.fields.first?.value.intValue, 1)
    }

    func testLiteralListStatesTheDeclaredLiteralUnion() throws {
        let slot = BamlSlots.list(BamlSlot<String>.oneOf(.literal("draft"), .literal("sent")))
        let encoded = try ["draft"]._bamlEncode(as: slot).raw

        guard case .list(let listType)? = encoded.valueType.ty,
              case .union(let union)? = listType.item.ty
        else {
            return XCTFail("expected a list of a union, got \(encoded.valueType)")
        }
        XCTAssertEqual(union.options.map(\.literal.stringValue), ["draft", "sent"])
        guard case .listValue(let list)? = encoded.value else {
            return XCTFail("expected a list payload")
        }
        XCTAssertFalse(list.values[0].hasValueType)
    }

    func testClassStatesLiteralTypeArgumentsAndPassesThemToFields() throws {
        let slot = BamlSlot<ListBox<String>>._classType("user.ListBox", BamlSlot<String>.literal("a"))
        let encoded = try ListBox(items: ["a"])._bamlEncode(as: slot).raw

        guard case .classTy(let classType)? = encoded.valueType.ty else {
            return XCTFail("expected a class value_type")
        }
        XCTAssertEqual(classType.typeArgs.first?.literal.stringValue, "a")
        guard case .classValue(let payload)? = encoded.value,
              case .list(let fieldType)? = payload.fields.first?.value.valueType.ty
        else {
            return XCTFail("expected the field to state a list type")
        }
        XCTAssertEqual(fieldType.item.literal.stringValue, "a")
    }

    func testMediaDescriptorsSpellTheMediaType() {
        let kinds: [(BamlMedia.Kind, BamlBridge_Cffi_V1_BamlTyMediaKind)] = [
            (.image, .image), (.audio, .audio), (.video, .video), (.pdf, .pdf),
        ]
        for (kind, expected) in kinds {
            let list = BamlSlots.list(BamlSlot<String>._leaf(.media(kind))).type.raw
            guard case .list(let listType)? = list.ty, case .media(let media)? = listType.item.ty else {
                return XCTFail("expected a list of media for \(kind)")
            }
            XCTAssertEqual(media.kind, expected)
        }
        guard case .media(let any)? = BamlTypeDescriptor.anyMedia.raw.ty else {
            return XCTFail("expected the media type")
        }
        XCTAssertEqual(any.kind, .generic)
    }

    func testNullBearingAliasListStatesTheAlias() throws {
        let encoded = try [JsonLike?.none, .number(1)]._bamlEncode().raw
        guard case .list(let listType)? = encoded.valueType.ty,
              case .typeAlias(let alias)? = listType.item.ty
        else {
            return XCTFail("expected json[], got \(encoded.valueType)")
        }
        XCTAssertEqual(alias.name, "baml.json.json")
    }

    func testOptionalElementsStateTheirNull() throws {
        let encoded = try [Int?.none, 1]._bamlEncode().raw
        guard case .list(let listType)? = encoded.valueType.ty,
              case .optional(let optional)? = listType.item.ty
        else {
            return XCTFail("expected int?[], got \(encoded.valueType)")
        }
        XCTAssertEqual(optional.inner.primitive.kind, .bamlTyPrimitiveInt)
    }

    func testOutboundUnionResolvesSelectedTypeThroughSelfType() throws {
        var payload = BamlBridge_Cffi_V1_BamlOutboundValue()
        payload.listValue = BamlBridge_Cffi_V1_BamlValueList()

        var union = BamlBridge_Cffi_V1_BamlValueUnionVariant()
        union.value = payload
        union.selfType = BamlTypeDescriptor.union([
            .null,
            .list(.string),
            .list(.int),
        ]).raw
        union.valueOptionName = "string[]"
        union.selectedOptionIndex = 2

        var wrapped = BamlBridge_Cffi_V1_BamlOutboundValue()
        wrapped.unionVariantValue = union
        let decoded = try BamlUnion2<[String], [Int]>._bamlDecode(
            BamlOutboundValue(wrapped)
        )

        guard case .t1(let ints) = decoded else {
            return XCTFail("selected type should select the compact int[] arm")
        }
        XCTAssertEqual(ints, [])
    }

    func testTypeValueIsRefused() {
        var cls = BamlBridge_Cffi_V1_BamlTyClass()
        cls.name = "user.Box"
        var raw = BamlBridge_Cffi_V1_BamlOutboundValue()
        raw.tyValue.classTy = cls

        XCTAssertThrowsError(try Int._bamlDecode(BamlOutboundValue(raw))) { error in
            guard case BamlDecodeError.typeMismatch(let expected, let got) = error else {
                return XCTFail("expected BamlDecodeError.typeMismatch, got \(error)")
            }
            XCTAssertEqual(expected, "Int")
            XCTAssertEqual(got, "type reference")
        }
    }

    func testLiveKeysFindsEveryOccurrence() {
        var param = BamlBridge_Cffi_V1_BamlTyFunctionParam()
        param.ty.classTy.head = .live(1)
        var binding = BamlBridge_Cffi_V1_BamlTyAssociatedBinding()
        binding.ty.enumVariant.head = .live(3)
        var interface = BamlBridge_Cffi_V1_BamlTyInterface()
        interface.head = .live(2)
        interface.bindings = [binding]
        var function = BamlBridge_Cffi_V1_BamlTyFunction()
        function.params = [param]
        function.ret.interface = interface
        function.throws.future.value.typeAlias.name = "user.Alias"
        function.throws.future.error.list.item.enum.head = .live(1)
        var ty = BamlBridge_Cffi_V1_BamlTy()
        ty.function = function

        XCTAssertEqual(liveKeys(ty), [1, 2, 3, 1])
    }

    func testValueNestedPastTheWireBoundIsRefused() throws {
        func nested(_ depth: Int) -> Nest {
            (0..<depth).reduce(Nest.leaf) { inner, _ in .list([inner]) }
        }
        XCTAssertEqual(BamlValueNesting.maxDepth, 50)
        var level = try nested(BamlValueNesting.maxDepth)._bamlEncode().raw
        for _ in 0..<BamlValueNesting.maxDepth {
            guard case .listValue(let list)? = level.value, list.values.count == 1 else {
                return XCTFail("expected a one-item list, got \(level)")
            }
            level = list.values[0]
        }
        XCTAssertEqual(level.intValue, 0)

        XCTAssertThrowsError(try nested(BamlValueNesting.maxDepth + 1)._bamlEncode()) { error in
            guard let error = error as? BamlError else {
                return XCTFail("expected BamlError, got \(error)")
            }
            XCTAssertEqual(error.className, "baml.errors.InvalidArgument")
            XCTAssertTrue(error.message.contains("more than 50 deep"), error.message)
        }
    }
}

private struct Box<T: BamlCodableValue>: BamlTyped {
    var value: T

    static var _bamlSlot: BamlSlot<Self> { ._classType("user.Box", BamlSlot<T>.own) }

    func _bamlEncode(as slot: BamlSlot<Self>) throws -> BamlInboundValue {
        let argument0: BamlSlot<T> = slot._classArgument(0)
        return try .baml_class(slot, [BamlField("value", self.value, as: argument0)])
    }
}

private struct ListBox<T: BamlCodableValue>: BamlTyped {
    var items: [T]

    static var _bamlSlot: BamlSlot<Self> { ._classType("user.ListBox", BamlSlot<T>.own) }

    func _bamlEncode(as slot: BamlSlot<Self>) throws -> BamlInboundValue {
        let argument0: BamlSlot<T> = slot._classArgument(0)
        return try .baml_class(slot, [BamlField("items", self.items, as: BamlSlots.list(argument0))])
    }
}

private indirect enum Nest: BamlTyped, BamlLeafEncodable {
    case leaf
    case list([Nest])

    static var _bamlSlot: BamlSlot<Self> { ._leaf(.typeAlias("user.Nest")) }

    func _bamlEncode(as _: BamlSlot<Self>) throws -> BamlInboundValue {
        switch self {
        case .leaf: return 0._bamlEncode(as: BamlSlot<Int>.own)
        case .list(let items): return try items._bamlEncode(as: BamlSlots.list(BamlSlot<Nest>.own))
        }
    }
}

private enum JsonLike: BamlTyped, BamlLeafEncodable {
    case number(Int)

    static var _bamlSlot: BamlSlot<Self> { ._leaf(.typeAlias("baml.json.json")) }
    static var _bamlOptionalSlot: BamlSlot<Self?> { BamlSlots.nullable(_bamlSlot) }

    func _bamlEncode(as _: BamlSlot<Self>) -> BamlInboundValue {
        switch self {
        case .number(let value): return value._bamlEncode(as: BamlSlot<Int>.own)
        }
    }
}
