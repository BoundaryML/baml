import XCTest
import Foundation
import Baml

final class TestStdlibEntrypoints: XCTestCase {
    func test_stdlib_entrypoints_native_argv_callable_as_entry_point() throws {
        let args = try Baml.baml.sys.argv_sync()
        XCTAssertEqual(args, try Baml.baml.sys.argv_sync())
    }

    func test_stdlib_entrypoints_sysop_fs_exists_callable_as_entry_point() throws {
        XCTAssertTrue(try Baml.baml.fs.exists_sync(path: "."))
    }

    func test_stdlib_entrypoints_compiler_intrinsics_are_not_emitted_as_entry_points() throws {
        let sourcesDir = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Baml")

        let vendorSource = try? String(
            contentsOf: sourcesDir.appendingPathComponent("vendor.swift"),
            encoding: .utf8
        )
        if let vendorSource {
            for forbidden in ["func info(", "func debug(", "func warn(", "func error("] {
                XCTAssertFalse(
                    vendorSource.contains(forbidden),
                    "compiler intrinsic leaked into vendor.swift: \(forbidden)"
                )
            }
        }

        let bamlSource = try String(
            contentsOf: sourcesDir.appendingPathComponent("baml.swift"),
            encoding: .utf8
        )
        XCTAssertFalse(
            bamlSource.contains("\"baml.events.send\""),
            "compiler intrinsic baml.events.send leaked into baml.swift"
        )
    }
}
