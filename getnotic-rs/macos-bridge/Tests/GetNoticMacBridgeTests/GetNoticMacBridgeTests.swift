import XCTest
@testable import GetNoticMacBridge

final class GetNoticMacBridgeTests: XCTestCase {
    func testCStringOwnershipSurfaceIsCallable() {
        let value = getnotic_macos_frontmost_name()
        getnotic_macos_free_string(value)
    }
}
