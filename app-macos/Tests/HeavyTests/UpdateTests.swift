import Foundation
import Testing
@testable import Heavy

@MainActor
struct UpdateTests {
    private func release(_ tag: String, _ files: [String] = ["heavy-macos.zip"]) throws -> Updates.Release {
        let assets = files.map { "{\"name\": \"\($0)\", \"size\": 1}" }.joined(separator: ",")
        let text = "{\"tag_name\": \"\(tag)\", \"html_url\": \"https://github.com/x/y\", \"draft\": false, \"assets\": [\(assets)]}"
        return try #require(try Updates.read(Data(text.utf8)))
    }

    @Test(arguments: [("0.9.8", "v0.9.9", true), ("0.9.8", "v0.10.0", true), ("0.9.8", "v1.0", true),
                      ("0.9.8", "v0.9.8", false), ("1.0", "v1.0.0", false), ("0.10.0", "v0.9.9", false)])
    func onlyNewerVersionsCount(current: String, tag: String, expected: Bool) throws {
        #expect(try release(tag).isUpdate(for: current) == expected)
    }

    @Test func aReleaseForOtherSystemsIsNoUpdate() throws {
        #expect(try !release("v2.0.0", ["heavy-linux-x86_64.tar.gz"]).isUpdate(for: "0.9.8"))
    }
}
