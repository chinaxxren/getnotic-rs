import XCTest
@testable import GetNoticMacBridge

final class GetNoticMacBridgeTests: XCTestCase {
    func testCStringOwnershipSurfaceIsCallable() {
        let value = getnotic_macos_frontmost_name()
        getnotic_macos_free_string(value)
    }

    func testAudioRingWrapsAndDropsOldestSamplesWhenFull() {
        let ring = AudioRing(capacity: 5)
        [1, 2, 3, 4].withUnsafeBufferPointer { ring.append($0) }
        var first = [Float](repeating: 0, count: 2)
        XCTAssertEqual(ring.read(into: &first, capacity: first.count), 2)
        XCTAssertEqual(first, [1, 2])

        [5, 6, 7, 8].withUnsafeBufferPointer { ring.append($0) }
        var remaining = [Float](repeating: 0, count: 8)
        let count = ring.read(into: &remaining, capacity: remaining.count)
        XCTAssertEqual(Array(remaining.prefix(count)), [4, 5, 6, 7, 8])
    }
}
