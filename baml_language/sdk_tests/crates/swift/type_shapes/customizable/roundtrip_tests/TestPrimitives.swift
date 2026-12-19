import XCTest
import Foundation
import Baml
import BamlBridge

final class TestPrimitives: XCTestCase {
    func test_primitives_return_int() throws {
        XCTAssertEqual(try Baml.primitives.return_int_sync(), 42)
    }

    func test_primitives_return_float() throws {
        XCTAssertEqual(try Baml.primitives.return_float_sync(), 3.14)
    }

    func test_primitives_return_string() throws {
        XCTAssertEqual(try Baml.primitives.return_string_sync(), "hello")
    }

    func test_primitives_return_bool() throws {
        XCTAssertEqual(try Baml.primitives.return_bool_sync(), true)
    }

    func test_primitives_return_null() throws {
        try Baml.primitives.return_null_sync()
    }

    func test_primitives_round_trip_int() throws {
        XCTAssertEqual(try Baml.primitives.round_trip_int_sync(x: 7), 7)
    }

    func test_primitives_round_trip_float() throws {
        XCTAssertEqual(try Baml.primitives.round_trip_float_sync(x: 2.5), 2.5)
    }

    func test_primitives_round_trip_string() throws {
        XCTAssertEqual(try Baml.primitives.round_trip_string_sync(x: "hi"), "hi")
    }

    func test_primitives_round_trip_bool() throws {
        XCTAssertEqual(try Baml.primitives.round_trip_bool_sync(x: false), false)
    }

    func test_primitives_round_trip_null() throws {
        try Baml.primitives.round_trip_null_sync(x: BamlNull())
    }

    func test_primitives_round_trip_uint8_array() throws {
        XCTAssertEqual(
            try Baml.primitives.round_trip_uint8_array_sync(b: Data([0x00, 0x01, 0x02])),
            Data([0x00, 0x01, 0x02])
        )
    }

    func test_primitives_round_trip_primitives() throws {
        let p = Baml.primitives.Primitives(
            int_field: 1,
            float_field: 1.5,
            string_field: "s",
            bool_field: true,
            null_field: BamlNull(),
            uint8array_field: Data([0x61, 0x62])
        )
        XCTAssertEqual(try Baml.primitives.round_trip_primitives_sync(p: p), p)
    }

    func test_primitives_round_trip_primitives_float_field_accepts_int() throws {
        let p = Baml.primitives.Primitives(
            int_field: 1,
            float_field: 2,
            string_field: "s",
            bool_field: true,
            null_field: BamlNull(),
            uint8array_field: Data([0x61, 0x62])
        )
        let result = try Baml.primitives.round_trip_primitives_sync(p: p)
        XCTAssertEqual(result.float_field, 2.0)
    }

    func test_primitives_round_trip_int_async() async throws {
        let result = try await Baml.primitives.round_trip_int(x: 7)
        XCTAssertEqual(result, 7)
    }
}
