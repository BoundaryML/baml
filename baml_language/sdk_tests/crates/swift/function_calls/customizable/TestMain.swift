import XCTest
import Baml

final class TestMain: XCTestCase {
    func test_main_hello_world_returns_literal() throws {
        XCTAssertEqual(try Baml.hello_world_sync(), "hello world")
    }

    func test_main_single_required_arg_round_trips() throws {
        XCTAssertEqual(try Baml.single_required_arg_sync(value: "hi"), "hi")
    }
}
