import XCTest
import Foundation
import Baml
import BamlBridge

final class TestMain: XCTestCase {
    func test_main_types_and_bindings_reachable() {
        _ = Baml.lorem.Resume.self
        _ = Baml.lorem.StreamingDoc.self
        _ = Baml.ipsum.Sentiment.self
    }

    func test_main_ipsum_sentiment_enum_shape() {
        XCTAssertEqual(
            Set(Baml.ipsum.Sentiment.allCases.map(\.rawValue)),
            ["POSITIVE", "NEGATIVE", "NEUTRAL"]
        )
    }


}
