import XCTest
import Baml
import BamlBridge

private typealias Sap = Baml.baml.sap
private typealias G = Baml.generic_tests

final class TestGenericReferences: XCTestCase {
    func test_generic_references_method_binds_the_class_type_argument_from_its_receiver() async throws {
        let ints = try await Sap._new_parse_cache(T: Int.self)
        let asyncResult = try await ints._parse_final(json: "41")
        XCTAssertEqual(asyncResult, 41)
        XCTAssertEqual(try ints._parse_final_sync(json: "41"), 41)
        let strings = try Sap._new_parse_cache_sync(T: Swift.String.self)
        XCTAssertEqual(try strings._parse_final_sync(json: "41"), "41")
    }

    func test_generic_references_reference_carries_its_type_arguments() throws {
        _ = try Sap._new_parse_cache_sync(T: Swift.String.self)
        let strings: Sap._ParseCache<Swift.String> = try BamlRuntime.shared.callSync(
            "baml.sap._new_parse_cache",
            args: [],
            typeArgs: [BamlTypeArgument("T", BamlSlot<Swift.String>.own.type)],
            returns: BamlSlot<Sap._ParseCache<Swift.String>>.own
        )
        XCTAssertEqual(try strings._parse_final_sync(json: "41"), "41")
    }

    func test_generic_references_one_engine_instance_is_one_reference() async throws {
        let cache = try Sap._new_parse_cache_sync(T: Int.self)
        let same = try await G.identity(x: cache)
        XCTAssertEqual(same, cache)
        XCTAssertEqual(try G.identity_sync(x: cache), cache)
        XCTAssertNotEqual(try Sap._new_parse_cache_sync(T: Int.self), cache)
    }
}
