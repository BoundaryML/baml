import Foundation
import XCTest

@testable import BamlBridge

final class MediaTests: XCTestCase {
    func testNamedContentSurvivesThePortablePayload() throws {
        let handle = try BamlMedia.fromFileContent(
            .image, file: "/nowhere/cat.jpg", base64: "aGk=", mimeType: nil)
        let media = try XCTUnwrap(handle.portableMedia)
        XCTAssertEqual(media.fileContent.name, "cat.jpg")
        XCTAssertEqual(media.fileContent.base64, "aGk=")
        XCTAssertEqual(media.mimeType, "image/jpeg")
        let decoded = try XCTUnwrap(BamlMedia.decodePortable(media).portableMedia)
        XCTAssertEqual(decoded.fileContent.name, "cat.jpg")
        XCTAssertEqual(decoded.fileContent.base64, "aGk=")
    }

    func testPortableMediaWithoutAKindIsRefused() {
        for raw in [0, 5, 42] {
            var media = BamlBridge_Cffi_V1_BamlValueMedia()
            media.media = BamlBridge_Cffi_V1_MediaTypeEnum(rawValue: raw)!
            media.base64 = "aGk="
            XCTAssertThrowsError(try BamlMedia.decodePortable(media), "kind \(raw)")
        }
    }

    func testThePortablePayloadCarriesTheMimeTypeTheRuntimeChose() throws {
        let pdf = try BamlMedia.fromUrl(.pdf, "https://example.com/doc", mimeType: nil)
        XCTAssertEqual(try BamlMedia.mimeType(of: pdf), "application/pdf")
        XCTAssertEqual(try XCTUnwrap(pdf.portableMedia).mimeType, "application/pdf")
        let image = try BamlMedia.fromUrl(.image, "https://example.com/pic", mimeType: nil)
        XCTAssertNil(try BamlMedia.mimeType(of: image))
        XCTAssertFalse(try XCTUnwrap(image.portableMedia).hasMimeType)
    }

    func testOnlyContentReadFromAFileHasAName() throws {
        let plain = try XCTUnwrap(
            BamlMedia.fromBase64(.image, "aGk=", mimeType: nil).portableMedia)
        XCTAssertEqual(plain.base64, "aGk=")
        XCTAssertNil(plain.value.flatMap { value -> String? in
            if case .fileContent(let content) = value { return content.name }
            return nil
        })
    }
}
