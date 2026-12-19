import XCTest
import Baml
@testable import BamlBridge

private struct Held: Error {
    let name: String
}

private var registry: HostCallableRegistry { .shared }

private func registerHostValue(_ name: String) -> BamlHandle {
    BamlHandle(key: registry.register(.opaqueError(Held(name: name))), handleType: .hostValueOpaque)
}

private func releasedByTheEngine(_ key: UInt64, held: UInt64) throws -> Bool {
    let deadline = Date().addingTimeInterval(5)
    repeat {
        try Baml.baml.sys.collect_garbage_sync()
        if registry.references(to: key) == held { return true }
    } while Date() < deadline
    return false
}

final class TestHostValues: XCTestCase {
    func test_host_values_round_trip_as_the_same_value() throws {
        let sent = registerHostValue("mine")
        defer { registry.release(sent.key, count: 1) }
        let back = try Baml.host_value_tests.echo_host_value_sync(value: sent)
        XCTAssertEqual(back, sent)
    }

    func test_host_values_sent_twice_are_one_value_to_baml() throws {
        let sent = registerHostValue("twice")
        let other = registerHostValue("other")
        defer {
            registry.release(sent.key, count: 1)
            registry.release(other.key, count: 1)
        }
        XCTAssertTrue(try Baml.host_value_tests.same_host_value_sync(a: sent, b: sent))
        XCTAssertFalse(try Baml.host_value_tests.same_host_value_sync(a: sent, b: other))
    }

    func test_host_value_decoded_twice_is_one_value() throws {
        let sent = registerHostValue("decoded twice")
        defer { registry.release(sent.key, count: 1) }
        let back = try Baml.host_value_tests.twice_host_value_sync(value: sent)
        XCTAssertEqual(back.count, 2)
        XCTAssertEqual(back[0], back[1])
        XCTAssertEqual(back[0], sent)
    }

    func test_host_value_back_decodes_after_baml_collects_garbage() throws {
        let sent = registerHostValue("pinned")
        let key = sent.key
        for _ in 0..<16 {
            let back = try Baml.host_value_tests.echo_host_value_sync(value: sent)
            try Baml.baml.sys.collect_garbage_sync()
            XCTAssertEqual(back, sent)
            XCTAssertTrue(try Baml.host_value_tests.same_host_value_sync(a: back, b: sent))
        }
        XCTAssertTrue(try releasedByTheEngine(key, held: 1))
        registry.release(key, count: 1)
        XCTAssertNil(registry.lookup(key))
        XCTAssertThrowsError(try Baml.host_value_tests.echo_host_value_sync(value: sent))
    }

    func test_host_values_of_a_rolled_back_call_give_back_only_its_references() throws {
        let held = registerHostValue("held")
        let gone = registerHostValue("gone")
        registry.release(gone.key, count: 1)
        XCTAssertThrowsError(try Baml.host_value_tests.same_host_value_sync(a: held, b: gone))
        XCTAssertEqual(registry.references(to: held.key), 1)
        registry.release(held.key, count: 1)
        XCTAssertNil(registry.lookup(held.key))
    }

    func test_host_values_raised_by_a_callback_are_given_back() throws {
        let before = registry.registeredKeys
        for attempt in 0..<16 {
            let raised = Held(name: "raised \(attempt)")
            do {
                _ = try Baml.host_callable_tests.propagate_throwing_callback_sync(
                    callback: { _ in throw raised },
                    value: attempt
                )
                XCTFail("expected the raised error")
            } catch let error as Held {
                XCTAssertEqual(error.name, raised.name)
            }
            try Baml.baml.sys.collect_garbage_sync()
        }
        let deadline = Date().addingTimeInterval(5)
        while !registry.registeredKeys.isSubset(of: before), Date() < deadline {
            try Baml.baml.sys.collect_garbage_sync()
        }
        XCTAssertTrue(registry.registeredKeys.isSubset(of: before))
    }
}
