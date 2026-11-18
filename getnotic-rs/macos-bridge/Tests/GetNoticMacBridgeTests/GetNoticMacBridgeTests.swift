import XCTest
@testable import GetNoticMacBridge

final class GetNoticMacBridgeTests: XCTestCase {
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

    @MainActor
    func testAppleTranslationChecksInstalledAssetsWithoutDownloading() async throws {
        guard appleLanguageAvailable(false) else {
            throw XCTSkip("Apple Translation requires macOS 26.")
        }
        let status: Int32 = await withCheckedContinuation { continuation in
            let context = Unmanaged.passRetained(AppleAssetCheck(continuation)).toOpaque()
            "en".withCString { source in
                "zh".withCString { target in
                    appleLanguageAsset(source, target, false, context) { context, status, _ in
                        Unmanaged<AppleAssetCheck>.fromOpaque(context!).takeRetainedValue()
                            .continuation.resume(returning: status)
                    }
                }
            }
        }
        XCTAssertTrue(status == 0 || status == 1)
    }
}

private final class AppleAssetCheck {
    let continuation: CheckedContinuation<Int32, Never>
    init(_ continuation: CheckedContinuation<Int32, Never>) {
        self.continuation = continuation
    }
}
