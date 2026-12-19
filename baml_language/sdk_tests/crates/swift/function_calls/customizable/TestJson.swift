import XCTest
import Baml
import BamlBridge

private typealias Json = Baml.baml.json.json

private func nestedJson(_ depth: Int) -> Json {
    (0..<depth).reduce(Json(1)) { inner, _ in Json([inner]) }
}

private func nestedJsonObjects(_ depth: Int) -> Json {
    (0..<depth).reduce(Json(1)) { inner, _ in Json(["k": inner]) }
}

private func assertRefusedAsTooDeep(
    _ error: any Error,
    file: StaticString = #filePath,
    line: UInt = #line
) {
    guard let error = error as? BamlError else {
        return XCTFail("expected BamlError, got \(error)", file: file, line: line)
    }
    XCTAssertEqual(error.className, "baml.errors.InvalidArgument", file: file, line: line)
    let message = (try? error.value(as: Baml.baml.errors.InvalidArgument.self))?.message ?? ""
    XCTAssertTrue(message.contains("100 nested wire messages"), message, file: file, line: line)
}

private func assertBridgeFailure(
    _ error: any Error,
    file: StaticString = #filePath,
    line: UInt = #line
) {
    guard let panic = error as? BamlPanic else {
        return XCTFail("expected BamlPanic, got \(error)", file: file, line: line)
    }
    XCTAssertEqual(panic.className, "baml.panics.SdkPanic", panic.message, file: file, line: line)
}

private func jsonFixtureObject() -> Json {
    Json([
        "type": Json("ok"),
        "nested": Json([
            "list": Json([Json(1), Json(["deep": Json("found")])])
        ]),
    ])
}

final class TestJson: XCTestCase {
    func test_host_supplied_json_supports_typed_narrowing() throws {
        let object = jsonFixtureObject()

        XCTAssertEqual(try Baml.go_json_tests.json_kind_sync(value: object), "object")
        XCTAssertEqual(try Baml.go_json_tests.json_kind_sync(value: Json([Json(1)])), "array")
        XCTAssertEqual(try Baml.go_json_tests.json_kind_sync(value: Json("text")), "string")
        XCTAssertEqual(try Baml.go_json_tests.json_kind_sync(value: Json(3)), "other")
        XCTAssertEqual(
            try Baml.go_json_tests.json_kind_sync(
                value: Json(try BamlBigInt(hexadecimal: "18ee90ff6c373e0ee4e3f0ad2"))
            ),
            "other"
        )

        XCTAssertEqual(
            try Baml.go_json_tests.json_path_string_sync(value: object, selector: ".type"),
            "ok"
        )
        XCTAssertEqual(
            try Baml.go_json_tests.json_path_string_sync(value: object, selector: ".nested.list[1].deep"),
            "found"
        )
        XCTAssertEqual(
            try Baml.go_json_tests.json_path_string_or_sync(
                value: object,
                selector: ".missing",
                default: "fallback"
            ),
            "fallback"
        )

        do {
            _ = try Baml.go_json_tests.json_path_string_sync(value: object, selector: ".absent")
            XCTFail("expected BamlError")
        } catch let error as BamlError {
            let decoded = try error.value(as: Baml.baml.json.PathError.self)
            XCTAssertTrue(
                decoded.message.contains("missing field"),
                "unexpected PathError message: \(decoded.message)"
            )
        }
    }

    func test_json_returned_from_host_callback_supports_typed_narrowing() throws {
        let result = try Baml.go_json_tests.json_callback_kind_sync(
            callback: { value in Json(["wrapped": value]) },
            value: Json("payload")
        )
        XCTAssertEqual(result, "object")
    }

    func test_host_supplied_empty_and_null_bearing_json_containers_state_the_alias() throws {
        XCTAssertEqual(try Baml.go_json_tests.json_kind_sync(value: Json([Json?]())), "array")
        XCTAssertEqual(try Baml.go_json_tests.json_kind_sync(value: Json([String: Json?]())), "object")
        XCTAssertEqual(try Baml.go_json_tests.json_kind_sync(value: Json([nil, Json(1)])), "array")
        XCTAssertEqual(try Baml.go_json_tests.json_kind_sync(value: Json(["absent": nil])), "object")
    }

    func test_json_nested_deeper_than_the_wire_carries_is_refused_as_an_argument() throws {
        XCTAssertEqual(try Baml.go_json_tests.round_trip_json_sync(value: nestedJson(30)), nestedJson(30))
        for depth in [60, 1000] {
            XCTAssertThrowsError(try Baml.go_json_tests.round_trip_json_sync(value: nestedJson(depth))) {
                assertRefusedAsTooDeep($0)
            }
        }
        let refused = expectation(description: "the async call is refused")
        Task {
            do {
                _ = try await Baml.go_json_tests.round_trip_json(value: nestedJson(1000))
                XCTFail("a value nested 1000 deep crossed")
            } catch {
                assertRefusedAsTooDeep(error)
            }
            refused.fulfill()
        }
        wait(for: [refused], timeout: 60)
    }

    func test_json_nested_deeper_than_the_wire_carries_is_refused_as_a_callback_result() throws {
        XCTAssertEqual(
            try Baml.go_json_tests.call_json_callback_sync(callback: { _ in nestedJson(30) }, value: Json(1)),
            nestedJson(30)
        )
        for depth in [60, 200] {
            XCTAssertThrowsError(
                try Baml.go_json_tests.call_json_callback_sync(
                    callback: { _ in nestedJson(depth) },
                    value: Json(1)
                )
            ) {
                assertBridgeFailure($0)
            }
        }
    }

    func test_json_nested_at_the_wire_limit_crosses_and_one_level_more_is_refused() throws {
        XCTAssertEqual(try Baml.go_json_tests.json_kind_sync(value: nestedJson(48)), "array")
        XCTAssertEqual(try Baml.go_json_tests.json_kind_sync(value: nestedJsonObjects(32)), "object")
        XCTAssertThrowsError(try Baml.go_json_tests.json_kind_sync(value: nestedJson(49))) {
            assertRefusedAsTooDeep($0)
        }
        XCTAssertThrowsError(try Baml.go_json_tests.json_kind_sync(value: nestedJsonObjects(33))) {
            assertRefusedAsTooDeep($0)
        }

        XCTAssertEqual(
            try Baml.go_json_tests.json_callback_kind_sync(callback: { _ in nestedJson(48) }, value: Json(1)),
            "array"
        )
        XCTAssertEqual(
            try Baml.go_json_tests.json_callback_kind_sync(callback: { _ in nestedJsonObjects(32) }, value: Json(1)),
            "object"
        )
        XCTAssertThrowsError(
            try Baml.go_json_tests.json_callback_kind_sync(callback: { _ in nestedJson(49) }, value: Json(1))
        ) {
            assertBridgeFailure($0)
        }
        XCTAssertThrowsError(
            try Baml.go_json_tests.json_callback_kind_sync(callback: { _ in nestedJsonObjects(33) }, value: Json(1))
        ) {
            assertBridgeFailure($0)
        }
    }
}
