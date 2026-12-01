import Foundation

// The bridge also builds on toolchains that predate the macOS 26 SDK.
typealias AssetReply = @convention(c) (UnsafeMutableRawPointer?, Int32, UnsafePointer<CChar>?) -> Void
typealias SpeechReply = @convention(c) (UnsafeMutableRawPointer?, Int32, Double, Double, UnsafePointer<CChar>?) -> Void

@_cdecl("getnotic_apple_speech_available")
func appleSpeechAvailable() -> Bool {
    #if compiler(>=6.2) && canImport(Speech)
    if #available(macOS 26, *) {
        return SpeechTranscriber.isAvailable
    }
    #endif
    return false
}

@_cdecl("getnotic_apple_speech_asset")
func appleSpeechAsset(
    _ language: UnsafePointer<CChar>, _ download: Bool,
    _ context: UnsafeMutableRawPointer?, _ reply: AssetReply
) {
    #if compiler(>=6.2) && canImport(Speech)
    if #available(macOS 26, *) {
        let language = String(cString: language)
        Task.detached {
            do {
                let ready = try await speechAsset(language, download)
                reply(context, ready ? 1 : 0, nil)
            } catch {
                error.localizedDescription.withCString { reply(context, -1, $0) }
            }
        }
        return
    }
    #endif
    reply(context, -1, nil)
}

@_cdecl("getnotic_apple_speech_create")
func appleSpeechCreate(
    _ language: UnsafePointer<CChar>, _ terms: UnsafePointer<CChar>,
    _ context: UnsafeMutableRawPointer?, _ reply: SpeechReply
) -> UnsafeMutableRawPointer? {
    #if compiler(>=6.2) && canImport(Speech)
    if #available(macOS 26, *), SpeechTranscriber.isAvailable {
        return Unmanaged.passRetained(AppleSpeech(
            language: String(cString: language), terms: String(cString: terms), context: context, reply: reply
        )).toOpaque()
    }
    #endif
    return nil
}

@_cdecl("getnotic_apple_speech_feed")
func appleSpeechFeed(_ handle: UnsafeMutableRawPointer, _ samples: UnsafePointer<Float>, _ count: Int) -> Bool {
    #if compiler(>=6.2) && canImport(Speech)
    if #available(macOS 26, *) {
        return Unmanaged<AppleSpeech>.fromOpaque(handle).takeUnretainedValue().feed(samples, count)
    }
    #endif
    return false
}

@_cdecl("getnotic_apple_speech_finish")
func appleSpeechFinish(_ handle: UnsafeMutableRawPointer) {
    #if compiler(>=6.2) && canImport(Speech)
    if #available(macOS 26, *) {
        Unmanaged<AppleSpeech>.fromOpaque(handle).takeUnretainedValue().input.finish()
    }
    #endif
}

@_cdecl("getnotic_apple_speech_drop")
func appleSpeechDrop(_ handle: UnsafeMutableRawPointer) {
    #if compiler(>=6.2) && canImport(Speech)
    if #available(macOS 26, *) {
        let speech = Unmanaged<AppleSpeech>.fromOpaque(handle).takeRetainedValue()
        speech.task.cancel()
        speech.input.finish()
    }
    #endif
}

#if compiler(>=6.2) && canImport(Speech)
import AVFoundation
import Speech

private struct AssetError: LocalizedError {
    let errorDescription: String?
    init(_ message: String) { errorDescription = message }
}

@available(macOS 26, *)
private func speechModule(_ language: String) async throws -> SpeechTranscriber {
    let wanted = Locale.Language(identifier: language).maximalIdentifier
    guard SpeechTranscriber.isAvailable,
          let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: wanted))
    else { throw AssetError("Apple Speech does not support this language on this Mac.") }
    return SpeechTranscriber(locale: locale, preset: .timeIndexedProgressiveTranscription)
}

@available(macOS 26, *)
private func speechInstalled(_ module: SpeechTranscriber) async -> Bool {
    let installed = await SpeechTranscriber.installedLocales
    return module.selectedLocales.allSatisfy { installed.contains($0) }
}

@available(macOS 26, *)
private func speechAsset(_ language: String, _ download: Bool) async throws -> Bool {
    let module = try await speechModule(language)
    if await speechInstalled(module) { return true }
    if download, let request = try await AssetInventory.assetInstallationRequest(supporting: [module]) {
        try await request.downloadAndInstall()
    }
    return await speechInstalled(module)
}

@available(macOS 26, *)
private final class AppleSpeech {
    // Rust feeds the same 16 kHz mono PCM used by the shared WebSocket.
    private let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16_000, channels: 1, interleaved: true)!
    let input: AsyncStream<AnalyzerInput>.Continuation
    let task: Task<Void, Never>

    init(language: String, terms: String, context: UnsafeMutableRawPointer?, reply: SpeechReply) {
        let (sequence, input) = AsyncStream.makeStream(of: AnalyzerInput.self, bufferingPolicy: .bufferingOldest(250))
        self.input = input
        let format = self.format
        let address = context.map { UInt(bitPattern: $0) }
        let emit: @Sendable (Int32, Double, Double, String?) -> Void = { status, start, end, text in
            let context = address.flatMap { UnsafeMutableRawPointer(bitPattern: $0) }
            if let text {
                text.withCString { reply(context, status, start, end, $0) }
            } else {
                reply(context, status, start, end, nil)
            }
        }
        task = Task.detached {
            do {
                let module = try await speechModule(language)
                guard await speechInstalled(module) else {
                    throw AssetError("Download the Apple Speech language in Settings → Models first.")
                }
                let analyzer = SpeechAnalyzer(modules: [module], options: .init(priority: .userInitiated, modelRetention: .lingering))
                await withTaskCancellationHandler {
                    let results = Task {
                        for try await result in module.results {
                            let start = result.range.start.seconds
                            let end = result.range.end.seconds
                            guard start.isFinite, end.isFinite else { continue }
                            emit(result.isFinal ? 1 : 0, start, end, String(result.text.characters))
                        }
                    }
                    do {
                        if !terms.isEmpty {
                            let analysisContext = AnalysisContext()
                            analysisContext.contextualStrings[.general] = terms.split(whereSeparator: { $0.isNewline || $0 == "," })
                                .prefix(100).map { String($0.prefix(100)) }
                            try await analyzer.setContext(analysisContext)
                        }
                        try await analyzer.prepareToAnalyze(in: format)
                        if let end = try await analyzer.analyzeSequence(sequence) {
                            try await analyzer.finalizeAndFinish(through: end)
                        } else {
                            await analyzer.cancelAndFinishNow()
                        }
                        try await results.value
                        emit(2, 0, 0, nil)
                    } catch {
                        results.cancel()
                        await analyzer.cancelAndFinishNow()
                        _ = await results.result
                        emit(-1, 0, 0, error.localizedDescription)
                    }
                } onCancel: {
                    Task { await analyzer.cancelAndFinishNow() }
                }
            } catch {
                emit(-1, 0, 0, error.localizedDescription)
            }
        }
    }

    func feed(_ samples: UnsafePointer<Float>, _ count: Int) -> Bool {
        guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(count)),
              let channel = buffer.int16ChannelData?[0] else { return false }
        buffer.frameLength = AVAudioFrameCount(count)
        for index in 0..<count {
            channel[index] = Int16(clamping: Int(samples[index] * 32768))
        }
        if case .enqueued = input.yield(AnalyzerInput(buffer: buffer)) { return true }
        return false
    }
}
#endif
