import XCTest
import Baml
import BamlBridge

final class TestUnions: XCTestCase {
    func test_unions_round_trip_null_to_end() throws {
        XCTAssertEqual(try Baml.unions.round_trip_null_to_end_sync(u: .t0(1)), .t0(1))
        XCTAssertEqual(try Baml.unions.round_trip_null_to_end_sync(u: .t1("s")), .t1("s"))
        XCTAssertNil(try Baml.unions.round_trip_null_to_end_sync(u: nil))
    }

    func test_unions_round_trip_dedup() throws {
        XCTAssertEqual(try Baml.unions.round_trip_dedup_sync(u: .t0(2)), .t0(2))
        XCTAssertEqual(try Baml.unions.round_trip_dedup_sync(u: .t1("x")), .t1("x"))
    }

    func test_unions_round_trip_singleton_unwrap() throws {
        XCTAssertEqual(try Baml.unions.round_trip_singleton_unwrap_sync(u: 7), 7)
    }

    func test_unions_round_trip_optional_plus_null() throws {
        let t = Baml.unions.T(v: 1)
        XCTAssertEqual(try Baml.unions.round_trip_optional_plus_null_sync(u: .t0(t)), .t0(t))
        XCTAssertEqual(try Baml.unions.round_trip_optional_plus_null_sync(u: .t1("s")), .t1("s"))
        XCTAssertNil(try Baml.unions.round_trip_optional_plus_null_sync(u: nil))
    }

    func test_unions_round_trip_t() throws {
        XCTAssertEqual(try Baml.unions.round_trip_t_sync(t: Baml.unions.T(v: 4)), Baml.unions.T(v: 4))
    }

    func test_unions_round_trip_union_container() throws {
        let c = Baml.unions.UnionContainer(
            null_to_end: nil,
            dedup: .t1("d"),
            singleton_unwrap: 5,
            optional_plus_null: .t0(Baml.unions.T(v: 2))
        )
        XCTAssertEqual(try Baml.unions.round_trip_union_container_sync(c: c), c)
    }

    func test_round_trip_empty_list_preserves_selected_arm() throws {
        let strings: BamlUnion2<[String], [Int]> = .t0([])
        let ints: BamlUnion2<[String], [Int]> = .t1([])

        XCTAssertEqual(try Baml.unions.round_trip_str_or_int_list_sync(x: strings), strings)
        XCTAssertEqual(try Baml.unions.round_trip_str_or_int_list_sync(x: ints), ints)
    }

    func test_unions_consumption_surfaces() throws {
        let result = try Baml.unions.round_trip_dedup_sync(u: .init("hi"))

        switch result {
        case .t0(let n): XCTFail("unexpected int arm: \(n)")
        case .t1(let s): XCTAssertEqual(s, "hi")
        }

        let display = result.match(
            t0: { n in "int: \(n)" },
            t1: { s in "string: \(s)" }
        )
        XCTAssertEqual(display, "string: hi")

        XCTAssertEqual(result.value(as: String.self), "hi")
        XCTAssertNil(result.value(as: Int.self))
        XCTAssertTrue(result.holds(String.self))
        XCTAssertEqual(result.t1, "hi")
        XCTAssertNil(result.t0)
    }
}
