import AppKit
import XCTest
@testable import MacosNativeMenuSwift

final class AntigravityNavigationTests: XCTestCase {
    func testConversationRoutesRequireExactLocalID() {
        let id = UUID()
        let path = "/c/\(id.uuidString.lowercased())"
        XCTAssertEqual(antigravityConversationID(URL(string: "https://127.0.0.1:1234\(path)?project=abc")), id)
        XCTAssertEqual(antigravityConversationID(URL(string: "http://localhost:1234\(path)/")), id)
        for invalid in ["https://example.org\(path)", "https://localhost\(path)/other",
                        "https://localhost/?id=\(id)", "https://localhost/c/invalid", "file://localhost\(path)"] {
            XCTAssertNil(antigravityConversationID(URL(string: invalid)))
        }
    }

    func testPreservesDraftsAndUnreadableEditors() {
        XCTAssertTrue(antigravityEditorIsEmpty(""))
        XCTAssertTrue(antigravityEditorIsEmpty("\n"))
        XCTAssertFalse(antigravityEditorIsEmpty(nil))
        XCTAssertFalse(antigravityEditorIsEmpty(" "))
        XCTAssertFalse(antigravityEditorIsEmpty("Unsent draft"))
    }

    // Opt-in navigation smoke test. Never calls the submission function.
    func testLiveConversationSelection() throws {
        guard let raw = ProcessInfo.processInfo.environment["COCKPIT_TEST_CHAT_IDS"] else {
            throw XCTSkip("Set COCKPIT_TEST_CHAT_IDS to a comma-separated navigation sequence")
        }
        let app = try XCTUnwrap(NSRunningApplication.runningApplications(withBundleIdentifier: "com.google.antigravity").first)
        let application = AXUIElementCreateApplication(app.processIdentifier)
        AXUIElementSetAttributeValue(application, "AXManualAccessibility" as CFString, kCFBooleanTrue)
        func attr(_ node: AXUIElement, _ key: String) -> CFTypeRef? {
            var result: CFTypeRef?
            AXUIElementCopyAttributeValue(node, key as CFString, &result)
            return result
        }
        func current() -> UUID? {
            var pending = attr(application, "AXWindows") as? [AXUIElement] ?? []
            while let node = pending.popLast() {
                if attr(node, "AXRole") as? String == "AXWebArea",
                   let id = antigravityConversationID(attr(node, "AXURL") as? URL) { return id }
                pending.append(contentsOf: attr(node, "AXChildren") as? [AXUIElement] ?? [])
            }
            return nil
        }
        let original = try XCTUnwrap(current())
        defer { XCTAssertTrue(selectAntigravityConversation(original, in: app, eligible: { true })) }
        for item in raw.split(separator: ",") {
            let id = try XCTUnwrap(UUID(uuidString: String(item)))
            let title = ProcessInfo.processInfo.environment["COCKPIT_TEST_SEARCH_TITLE"] ?? ""
            let previous = current()
            XCTAssertFalse(selectAntigravityConversation(id, title: title, in: app, eligible: { false }))
            XCTAssertEqual(current(), previous)
            XCTAssertTrue(selectAntigravityConversation(id, title: title, in: app, eligible: { true }), "Could not select \(id)")
            XCTAssertEqual(current(), id)
        }
    }
}

// The application supplies this menu callback from Rust. SwiftPM links the
// native library on its own, and navigation must never dispatch a menu action.
@_cdecl("macos_native_menu_dispatch_action")
func unexpectedMenuAction(_ action: UnsafePointer<CChar>?, _ platform: UnsafePointer<CChar>?,
                          _ account: UnsafePointer<CChar>?) {
    XCTFail("Unexpected native menu action")
}
