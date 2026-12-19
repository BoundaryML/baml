import XCTest
import Baml

final class TestVoid: XCTestCase {
    func test_void_no_op() throws {
        try Baml.void.no_op_sync()
    }
}
