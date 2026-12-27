import XCTest
@testable import MacosNativeMenuSwift

final class CodexDesktopRecoveryTests: XCTestCase {
    func testDesktopWaitFailureDistinguishesMissingComposerFromDraft() {
        XCTAssertEqual(desktopWaitFailure(identified: false, sawComposer: false), 4)
        XCTAssertEqual(desktopWaitFailure(identified: false, sawComposer: true), 4)
        XCTAssertEqual(desktopWaitFailure(identified: true, sawComposer: false), 9)
        XCTAssertEqual(desktopWaitFailure(identified: true, sawComposer: true), 5)
    }
}
