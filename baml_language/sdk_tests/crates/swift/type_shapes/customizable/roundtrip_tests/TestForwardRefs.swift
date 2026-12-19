import XCTest
import Baml

final class TestForwardRefs: XCTestCase {
    func test_forward_refs_round_trip_rec_list() throws {
        let r: Baml.forward_refs.RecList = .t1([.t0(1), .t1([.t0(2), .t0(3)])])
        XCTAssertEqual(try Baml.forward_refs.round_trip_rec_list_sync(r: r), r)
    }

    func test_forward_refs_round_trip_rec_list_with_other() throws {
        XCTAssertEqual(
            try Baml.forward_refs.round_trip_rec_list_with_other_sync(r: .t0(1)),
            .t0(1)
        )
        let listy: Baml.forward_refs.RecListWithOther = .t2([.t0(1), .t0(2)])
        XCTAssertEqual(try Baml.forward_refs.round_trip_rec_list_with_other_sync(r: listy), listy)
    }

    func test_forward_refs_round_trip_other() throws {
        let o = Baml.forward_refs.Other(v: 7)
        XCTAssertEqual(try Baml.forward_refs.round_trip_other_sync(o: o), o)
    }

    func test_forward_refs_round_trip_node_symbol_exists() {
        _ = Baml.forward_refs.Node.self
    }
}
