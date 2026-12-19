import XCTest
import Baml
import BamlBridge

final class TestGenericMethods: XCTestCase {
    func test_generic_generic() throws {
        let w = try Baml.generics.make_wrapper_methods_sync(text: "hello")
        XCTAssertEqual(try w.get_value_or_marker_sync(), .t0("hello"))
    }

    func test_generic_generic_wrapper_get_value() throws {
        let w = try Baml.generics.make_wrapper_methods_sync(text: "hello")
        XCTAssertEqual(try w.get_value_sync(), "hello")
    }
}
