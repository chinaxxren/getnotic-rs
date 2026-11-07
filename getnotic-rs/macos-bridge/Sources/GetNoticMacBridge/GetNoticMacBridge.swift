import AppKit
import ApplicationServices
import CoreGraphics
import ImageIO
import ScreenCaptureKit
import Network

@available(macOS 13.0, *)
private final class AudioStreamOutput: NSObject, SCStreamOutput, SCStreamDelegate {
    let ring: UnsafeMutableRawPointer
    init(ring: UnsafeMutableRawPointer) {
        self.ring = ring
        // ScreenCaptureKit may deliver callbacks already queued after stopCapture.
        // Keep the Swift ring alive until the output object is finally released.
        _ = Unmanaged<AudioRing>.fromOpaque(ring).retain()
    }

    deinit {
        Unmanaged<AudioRing>.fromOpaque(ring).release()
    }
    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .audio,
              let format = CMSampleBufferGetFormatDescription(sampleBuffer),
              let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(format)?.pointee else { return }
        let channels = max(Int(asbd.mChannelsPerFrame), 1)
        let bytesPerSample = max(Int(asbd.mBitsPerChannel) / 8, 1)
        let frames = Int(CMSampleBufferGetNumSamples(sampleBuffer))
        guard frames > 0 else { return }

        // ScreenCaptureKit normally returns deinterleaved Float32 buffers.
        // Reading the CMBlockBuffer as interleaved makes every other sample
        // come from the wrong channel and produces harsh static in saved files.
        let bufferCount = max(channels, 1)
        let listSize = MemoryLayout<AudioBufferList>.size
            + max(0, bufferCount - 1) * MemoryLayout<AudioBuffer>.size
        let audioBuffers = AudioBufferList.allocate(maximumBuffers: bufferCount)
        defer { free(audioBuffers.unsafeMutablePointer) }
        var retainedBlock: CMBlockBuffer?
        let status = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            sampleBuffer,
            bufferListSizeNeededOut: nil,
            bufferListOut: audioBuffers.unsafeMutablePointer,
            bufferListSize: listSize,
            blockBufferAllocator: nil,
            blockBufferMemoryAllocator: nil,
            flags: kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
            blockBufferOut: &retainedBlock
        )
        guard status == noErr else { return }

        let list = UnsafeMutableAudioBufferListPointer(audioBuffers.unsafeMutablePointer)
        guard !list.isEmpty else { return }
        var samples = Array(repeating: Float.zero, count: frames)
        for buffer in list {
            guard let data = buffer.mData else { continue }
            let bufferChannels = max(Int(buffer.mNumberChannels), 1)
            let sampleCount = min(
                frames * bufferChannels,
                Int(buffer.mDataByteSize) / bytesPerSample
            )
            if asbd.mFormatFlags & kAudioFormatFlagIsFloat != 0,
               asbd.mBitsPerChannel == 32 {
                let values = data.assumingMemoryBound(to: Float.self)
                for i in 0..<sampleCount {
                    samples[i / bufferChannels] += values[i] / Float(channels)
                }
            } else if asbd.mFormatFlags & kAudioFormatFlagIsSignedInteger != 0,
                      asbd.mBitsPerChannel == 16 {
                let values = data.assumingMemoryBound(to: Int16.self)
                for i in 0..<sampleCount {
                    samples[i / bufferChannels] += Float(values[i]) / 32768.0 / Float(channels)
                }
            } else {
                return
            }
        }
        let ring = Unmanaged<AudioRing>.fromOpaque(ring).takeUnretainedValue()
        samples.withUnsafeBufferPointer { ring.append($0) }
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        audioStreamLock.lock()
        audioStreamRunning = false
        if audioStream === stream {
            audioStream = nil
            audioStreamOutput = nil
        }
        audioStreamLock.unlock()
    }
}

@available(macOS 13.0, *)
private var audioStream: SCStream?
private var audioStreamOutput: AudioStreamOutput?
private var audioStreamRunning = false
private let audioStreamLock = NSLock()

@available(macOS 13.0, *)
private func stopAudioStreamAndWait(_ stream: SCStream?) {
    guard let stream else { return }
    let semaphore = DispatchSemaphore(value: 0)
    Task {
        try? await stream.stopCapture()
        semaphore.signal()
    }
    _ = semaphore.wait(timeout: .now() + 10)
}

@_cdecl("getnotic_macos_audio_stream_running")
public func getnotic_macos_audio_stream_running() -> Bool {
    audioStreamLock.lock()
    defer { audioStreamLock.unlock() }
    return audioStreamRunning
}
private var statusItem: NSStatusItem?
private var applicationIcon: NSImage?
private var recordingPanel: NSPanel?
private var recordingPanelLabel: NSTextField?
private var eventTap: CFMachPort?
private var eventTapSource: CFRunLoopSource?
private var keyCallback: (@convention(c) (UInt16) -> Bool)?

private func setRecordingPanelVisible(_ visible: Bool) {
    let update = {
        if visible {
            if recordingPanel == nil {
                let size = NSSize(width: 220, height: 52)
                let panel = NSPanel(
                    contentRect: NSRect(origin: .zero, size: size),
                    styleMask: [.borderless, .nonactivatingPanel],
                    backing: .buffered,
                    defer: false
                )
                panel.level = .floating
                panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
                panel.hidesOnDeactivate = false
                panel.isOpaque = false
                panel.backgroundColor = .clear
                panel.hasShadow = true
                panel.isMovableByWindowBackground = true
                let view = NSVisualEffectView(frame: NSRect(origin: .zero, size: size))
                view.material = .hudWindow
                view.state = .active
                view.wantsLayer = true
                view.layer?.cornerRadius = 16
                view.layer?.masksToBounds = true
                let label = NSTextField(labelWithString: "正在录音")
                label.font = .systemFont(ofSize: 14, weight: .medium)
                label.textColor = .labelColor
                label.alignment = .center
                label.frame = NSRect(x: 12, y: 16, width: 196, height: 20)
                view.addSubview(label)
                panel.contentView = view
                recordingPanel = panel
                recordingPanelLabel = label
            }
            recordingPanelLabel?.stringValue = "正在录音"
            if let panel = recordingPanel, !panel.isVisible {
                let screen = NSScreen.main?.visibleFrame ?? .zero
                let origin = NSPoint(x: screen.midX - 110, y: screen.maxY - 90)
                panel.setFrameOrigin(origin)
                panel.orderFrontRegardless()
            }
        } else {
            recordingPanel?.orderOut(nil)
        }
    }
    if Thread.isMainThread { update() } else { DispatchQueue.main.async(execute: update) }
}

@_cdecl("getnotic_macos_recording_panel_toggle")
public func getnotic_macos_recording_panel_toggle() {
    let toggle = {
        setRecordingPanelVisible(!(recordingPanel?.isVisible ?? false))
    }
    if Thread.isMainThread { toggle() } else { DispatchQueue.main.async(execute: toggle) }
}

@_cdecl("getnotic_macos_recording_panel")
public func getnotic_macos_recording_panel(_ visible: Bool) {
    setRecordingPanelVisible(visible)
}

private func getnoticIcon(size: NSSize? = nil, recording: Bool = false) -> NSImage? {
    guard let image = applicationIcon else { return nil }
    image.isTemplate = false
    guard let size else { return image }

    let recorded = NSImage(size: size)
    recorded.lockFocus()
    image.draw(in: NSRect(origin: .zero, size: size))
    if recording {
        let diameter = size.width * 0.34
        let dot = NSRect(x: size.width - diameter, y: 0, width: diameter, height: diameter)
        NSColor.white.setStroke()
        let border = NSBezierPath(ovalIn: dot.insetBy(dx: 0.5, dy: 0.5))
        border.lineWidth = 1
        border.stroke()
        NSColor.systemRed.setFill()
        NSBezierPath(ovalIn: dot.insetBy(dx: 1, dy: 1)).fill()
    }
    recorded.unlockFocus()
    return recorded
}

@_cdecl("getnotic_macos_key_tap_start")
public func getnotic_macos_key_tap_start(_ callback: (@convention(c) (UInt16) -> Bool)?) -> Bool {
    keyCallback = callback
    guard eventTap == nil else { return true }
    let mask = (CGEventMask(1) << CGEventType.keyDown.rawValue)
    guard let tap = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap, options: .defaultTap, eventsOfInterest: mask, callback: { _, type, event, _ in
        guard type == .keyDown, let callback = keyCallback else { return Unmanaged.passUnretained(event) }
        let key = UInt16(event.getIntegerValueField(.keyboardEventKeycode))
        return callback(key) ? nil : Unmanaged.passUnretained(event)
    }, userInfo: nil) else { return false }
    eventTap = tap
    eventTapSource = CFMachPortCreateRunLoopSource(nil, tap, 0)
    if let source = eventTapSource { CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes) }
    CGEvent.tapEnable(tap: tap, enable: true)
    return true
}

@_cdecl("getnotic_macos_key_tap_stop")
public func getnotic_macos_key_tap_stop() {
    if let source = eventTapSource { CFRunLoopRemoveSource(CFRunLoopGetMain(), source, .commonModes) }
    if let tap = eventTap { CGEvent.tapEnable(tap: tap, enable: false) }
    eventTapSource = nil; eventTap = nil; keyCallback = nil
}

@_cdecl("getnotic_macos_post_key")
public func getnotic_macos_post_key(_ key: UInt16) {
    guard let down = CGEvent(keyboardEventSource: nil, virtualKey: key, keyDown: true),
          let up = CGEvent(keyboardEventSource: nil, virtualKey: key, keyDown: false) else { return }
    down.post(tap: .cghidEventTap)
    up.post(tap: .cghidEventTap)
}
private var menuCallback: (@convention(c) (UnsafePointer<CChar>) -> Void)?

private final class MenuActionTarget: NSObject {
    @objc func selected(_ sender: NSMenuItem) {
        guard let callback = menuCallback else { return }
        NSApplication.shared.activate(ignoringOtherApps: true)
        sender.identifier?.rawValue.withCString { callback($0) }
    }
}
private let menuActionTarget = MenuActionTarget()

@_cdecl("getnotic_macos_menu_bar_set_callback")
public func getnotic_macos_menu_bar_set_callback(_ callback: (@convention(c) (UnsafePointer<CChar>) -> Void)?) {
    menuCallback = callback
}
@_cdecl("getnotic_macos_menu_bar_start")
public func getnotic_macos_menu_bar_start(_ iconPNG: UnsafePointer<UInt8>?, _ length: Int) -> Bool {
    guard let iconPNG, length > 0,
          let icon = NSImage(data: Data(bytes: iconPNG, count: length)) else {
        NSLog("GetNotic could not decode its embedded app icon")
        return false
    }
    icon.isTemplate = false
    let install = {
        applicationIcon = icon
        guard statusItem == nil else { return }
        if let icon = getnoticIcon() {
            NSApplication.shared.applicationIconImage = icon
        }
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        item.button?.image = getnoticIcon(size: NSSize(width: 18, height: 18))
        item.button?.imagePosition = .imageOnly
        item.button?.toolTip = "GetNotic"
        let menu = NSMenu()
        menu.addItem(NSMenuItem(title: "GetNotic", action: nil, keyEquivalent: ""))
        menu.addItem(.separator())
        let quit = NSMenuItem(title: "Quit GetNotic", action: #selector(MenuActionTarget.selected(_:)), keyEquivalent: "q")
        quit.identifier = NSUserInterfaceItemIdentifier("quit")
        quit.target = menuActionTarget
        menu.addItem(quit)
        item.menu = menu
        statusItem = item
    }
    if Thread.isMainThread { install() } else { DispatchQueue.main.sync(execute: install) }
    return true
}

@_cdecl("getnotic_macos_menu_bar_stop")
public func getnotic_macos_menu_bar_stop() {
    let remove = {
        if let item = statusItem { NSStatusBar.system.removeStatusItem(item) }
        statusItem = nil
    }
    if Thread.isMainThread { remove() } else { DispatchQueue.main.sync(execute: remove) }
}

@_cdecl("getnotic_macos_menu_bar_recording")
public func getnotic_macos_menu_bar_recording(_ recording: Bool) {
    DispatchQueue.main.async {
        statusItem?.button?.title = ""
        statusItem?.button?.image = getnoticIcon(size: NSSize(width: 18, height: 18), recording: recording)
    }
}

@_cdecl("getnotic_macos_menu_bar_set_items")
public func getnotic_macos_menu_bar_set_items(_ json: UnsafePointer<CChar>?) {
    guard let json, let data = String(cString: json).data(using: .utf8),
          let items = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else { return }
    DispatchQueue.main.async {
        guard let statusItem else { return }
        let menu = NSMenu()
        for item in items {
            if item["separator"] as? Bool == true { menu.addItem(.separator()); continue }
            let title = item["label"] as? String ?? ""
            let id = item["id"] as? String ?? ""
            let enabled = item["enabled"] as? Bool ?? true
            let menuItem = NSMenuItem(title: title, action: #selector(MenuActionTarget.selected(_:)), keyEquivalent: "")
            menuItem.identifier = NSUserInterfaceItemIdentifier(id)
            menuItem.target = menuActionTarget
            menuItem.isEnabled = enabled
            menu.addItem(menuItem)
        }
        statusItem.menu = menu
    }
}

@_cdecl("getnotic_macos_start_audio_stream")
public func getnotic_macos_start_audio_stream(_ ring: UnsafeMutableRawPointer?) -> Bool {
    guard #available(macOS 13.0, *), let ring else { return false }
    audioStreamLock.lock()
    if let old = audioStream {
        audioStream = nil
        audioStreamOutput = nil
        audioStreamRunning = false
        audioStreamLock.unlock()
        stopAudioStreamAndWait(old)
        audioStreamLock.lock()
    }
    audioStreamLock.unlock()
    let semaphore = DispatchSemaphore(value: 0)
    var started = false
    let address = UInt(bitPattern: ring)
    Task {
        defer { semaphore.signal() }
        guard let content = try? await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true),
              let display = content.displays.first else { return }
        let filter = SCContentFilter(display: display, excludingWindows: [])
        let configuration = SCStreamConfiguration()
        configuration.capturesAudio = true
        configuration.excludesCurrentProcessAudio = true
        configuration.sampleRate = 48_000
        configuration.channelCount = 2
        let output = AudioStreamOutput(ring: UnsafeMutableRawPointer(bitPattern: address)!)
        let stream = SCStream(filter: filter, configuration: configuration, delegate: output)
        do {
            try stream.addStreamOutput(output, type: .audio, sampleHandlerQueue: .global(qos: .userInitiated))
            try await stream.startCapture()
            audioStream = stream
            audioStreamOutput = output
            audioStreamRunning = true
            started = true
        } catch {
            audioStream = nil
            audioStreamOutput = nil
            audioStreamRunning = false
        }
    }
    _ = semaphore.wait(timeout: .now() + 10)
    return started
}

@_cdecl("getnotic_macos_stop_audio_stream")
public func getnotic_macos_stop_audio_stream() {
    guard #available(macOS 13.0, *) else { return }
    audioStreamLock.lock()
    let stream = audioStream
    audioStream = nil
    audioStreamOutput = nil
    audioStreamRunning = false
    audioStreamLock.unlock()
    stopAudioStreamAndWait(stream)
}
import UserNotifications

final class AudioRing {
    private let lock = NSLock()
    private var samples: [Float]
    private let capacity: Int
    private var readIndex = 0
    private var writeIndex = 0
    private var count = 0

    init(capacity: Int = 480_000) {
        self.capacity = max(capacity, 1)
        samples = Array(repeating: 0, count: self.capacity)
    }

    func append(_ incoming: UnsafeBufferPointer<Float>) {
        guard let source = incoming.baseAddress, !incoming.isEmpty else { return }
        lock.lock(); defer { lock.unlock() }

        var sourceOffset = 0
        if incoming.count >= capacity {
            sourceOffset = incoming.count - capacity
            readIndex = 0
            writeIndex = 0
            count = 0
        }
        let length = incoming.count - sourceOffset
        let dropped = max(0, count + length - capacity)
        readIndex = (readIndex + dropped) % capacity
        count -= dropped

        let first = min(length, capacity - writeIndex)
        samples.withUnsafeMutableBufferPointer { destination in
            destination.baseAddress!.advanced(by: writeIndex)
                .update(from: source.advanced(by: sourceOffset), count: first)
            if first < length {
                destination.baseAddress!.update(
                    from: source.advanced(by: sourceOffset + first),
                    count: length - first
                )
            }
        }
        writeIndex = (writeIndex + length) % capacity
        count += length
    }

    func read(into output: UnsafeMutablePointer<Float>, capacity maximum: Int) -> Int {
        guard maximum > 0 else { return 0 }
        lock.lock(); defer { lock.unlock() }
        let length = min(maximum, count)
        guard length > 0 else { return 0 }

        let first = min(length, capacity - readIndex)
        samples.withUnsafeBufferPointer { source in
            output.update(from: source.baseAddress!.advanced(by: readIndex), count: first)
            if first < length {
                output.advanced(by: first).update(from: source.baseAddress!, count: length - first)
            }
        }
        readIndex = (readIndex + length) % capacity
        count -= length
        return length
    }
}

@_cdecl("getnotic_macos_audio_ring_create")
public func getnotic_macos_audio_ring_create() -> UnsafeMutableRawPointer {
    UnsafeMutableRawPointer(Unmanaged.passRetained(AudioRing()).toOpaque())
}

@_cdecl("getnotic_macos_audio_ring_destroy")
public func getnotic_macos_audio_ring_destroy(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    Unmanaged<AudioRing>.fromOpaque(handle).release()
}

@_cdecl("getnotic_macos_audio_ring_push")
public func getnotic_macos_audio_ring_push(
    _ handle: UnsafeMutableRawPointer?,
    _ samples: UnsafePointer<Float>?,
    _ count: Int
) {
    guard let handle, let samples, count > 0 else { return }
    let ring = Unmanaged<AudioRing>.fromOpaque(handle).takeUnretainedValue()
    ring.append(UnsafeBufferPointer(start: samples, count: count))
}

@_cdecl("getnotic_macos_audio_ring_read")
public func getnotic_macos_audio_ring_read(
    _ handle: UnsafeMutableRawPointer?,
    _ output: UnsafeMutablePointer<Float>?,
    _ capacity: Int
) -> Int {
    guard let handle, let output, capacity > 0 else { return 0 }
    let ring = Unmanaged<AudioRing>.fromOpaque(handle).takeUnretainedValue()
    return ring.read(into: output, capacity: capacity)
}

/// Small C ABI surface for the Rust app. Ownership of returned strings stays
/// with the caller and must be released with `getnotic_macos_free_string`.
@_cdecl("getnotic_macos_accessibility_granted")
public func getnotic_macos_accessibility_granted() -> Bool {
    AXIsProcessTrusted()
}

@_cdecl("getnotic_macos_request_accessibility")
public func getnotic_macos_request_accessibility() -> Bool {
    AXIsProcessTrustedWithOptions([
        kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true
    ] as CFDictionary)
}

@_cdecl("getnotic_macos_frontmost_bundle_id")
public func getnotic_macos_frontmost_bundle_id() -> UnsafeMutablePointer<CChar>? {
    copyCString(NSWorkspace.shared.frontmostApplication?.bundleIdentifier)
}

@_cdecl("getnotic_macos_frontmost_name")
public func getnotic_macos_frontmost_name() -> UnsafeMutablePointer<CChar>? {
    copyCString(NSWorkspace.shared.frontmostApplication?.localizedName)
}

/// Returns a privacy-filterable snapshot as UTF-8 JSON. Values are intentionally
/// limited to the focused window and control; no full accessibility tree is read.
@_cdecl("getnotic_macos_accessibility_snapshot")
public func getnotic_macos_accessibility_snapshot() -> UnsafeMutablePointer<CChar>? {
    guard AXIsProcessTrusted(), let app = NSWorkspace.shared.frontmostApplication else {
        return copyCString("{\"available\":false}")
    }
    let element = AXUIElementCreateApplication(app.processIdentifier)
    var window: CFTypeRef?
    var focused: CFTypeRef?
    AXUIElementCopyAttributeValue(element, kAXFocusedWindowAttribute as CFString, &window)
    AXUIElementCopyAttributeValue(element, kAXFocusedUIElementAttribute as CFString, &focused)
    let windowElement = window.map { unsafeBitCast($0, to: AXUIElement.self) } ?? element
    let focusedElement = focused.map { unsafeBitCast($0, to: AXUIElement.self) } ?? element
    let title = stringAttribute(windowElement, kAXTitleAttribute)
    let role = stringAttribute(focusedElement, kAXRoleAttribute)
    let value = stringAttribute(focusedElement, kAXValueAttribute)
    let secure = stringAttribute(focusedElement, kAXSubroleAttribute) == kAXSecureTextFieldSubrole
    var textParts: [String] = []
    var seen = Set<String>()
    collectText(windowElement, parts: &textParts, seen: &seen, nodes: 0)
    let object: [String: Any] = [
        "available": true,
        "app": app.localizedName ?? "",
        "bundle_id": app.bundleIdentifier ?? "",
        "window_title": title ?? "",
        "focused_role": role ?? "",
        "focused_value": secure ? "" : (value ?? ""),
        "focused_secure": secure,
        "visible_text": textParts.joined(separator: "\n"),
    ]
    guard let data = try? JSONSerialization.data(withJSONObject: object),
          let json = String(data: data, encoding: .utf8) else { return nil }
    return copyCString(json)
}

@_cdecl("getnotic_macos_ax_set_focused_value")
public func getnotic_macos_ax_set_focused_value(_ text: UnsafePointer<CChar>?) -> Bool {
    guard AXIsProcessTrusted(), let text,
          let app = NSWorkspace.shared.frontmostApplication else { return false }
    let appElement = AXUIElementCreateApplication(app.processIdentifier)
    var focused: CFTypeRef?
    guard AXUIElementCopyAttributeValue(appElement, kAXFocusedUIElementAttribute as CFString, &focused) == .success,
          let focused else { return false }
    let element = unsafeBitCast(focused, to: AXUIElement.self)
    if stringAttribute(element, kAXSubroleAttribute) == kAXSecureTextFieldSubrole { return false }
    let value = String(cString: text) as CFString
    return AXUIElementSetAttributeValue(element, kAXValueAttribute as CFString, value) == .success
}

@_cdecl("getnotic_macos_input_monitoring_granted")
public func getnotic_macos_input_monitoring_granted() -> Bool {
    CGPreflightListenEventAccess()
}

@_cdecl("getnotic_macos_request_input_monitoring")
public func getnotic_macos_request_input_monitoring() -> Bool {
    CGRequestListenEventAccess()
}

@_cdecl("getnotic_macos_ax_selected_text")
public func getnotic_macos_ax_selected_text() -> UnsafeMutablePointer<CChar>? {
    guard AXIsProcessTrusted(), let app = NSWorkspace.shared.frontmostApplication else { return nil }
    let appElement = AXUIElementCreateApplication(app.processIdentifier)
    var focused: CFTypeRef?
    guard AXUIElementCopyAttributeValue(appElement, kAXFocusedUIElementAttribute as CFString, &focused) == .success,
          let focused else { return nil }
    let element = unsafeBitCast(focused, to: AXUIElement.self)
    return copyCString(stringAttribute(element, kAXSelectedTextAttribute))
}

@_cdecl("getnotic_macos_ax_selection_json")
public func getnotic_macos_ax_selection_json() -> UnsafeMutablePointer<CChar>? {
    guard AXIsProcessTrusted(), let app = NSWorkspace.shared.frontmostApplication else { return nil }
    let appElement = AXUIElementCreateApplication(app.processIdentifier)
    var focused: CFTypeRef?
    guard AXUIElementCopyAttributeValue(appElement, kAXFocusedUIElementAttribute as CFString, &focused) == .success, let focused else { return nil }
    let element = unsafeBitCast(focused, to: AXUIElement.self)
    var raw: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, kAXSelectedTextRangeAttribute as CFString, &raw) == .success, let raw else { return nil }
    var range = CFRange()
    guard AXValueGetValue(unsafeBitCast(raw, to: AXValue.self), .cfRange, &range) else { return nil }
    return copyCString("{\"location\":\(range.location),\"length\":\(range.length)}")
}

@_cdecl("getnotic_macos_ax_set_selection")
public func getnotic_macos_ax_set_selection(_ location: Int64, _ length: Int64) -> Bool {
    guard AXIsProcessTrusted(), let app = NSWorkspace.shared.frontmostApplication else { return false }
    let appElement = AXUIElementCreateApplication(app.processIdentifier)
    var focused: CFTypeRef?
    guard AXUIElementCopyAttributeValue(appElement, kAXFocusedUIElementAttribute as CFString, &focused) == .success, let focused else { return false }
    var range = CFRange(location: CFIndex(location), length: CFIndex(length))
    guard let value = AXValueCreate(.cfRange, &range) else { return false }
    return AXUIElementSetAttributeValue(unsafeBitCast(focused, to: AXUIElement.self), kAXSelectedTextRangeAttribute as CFString, value) == .success
}

@_cdecl("getnotic_macos_ax_bounds_for_range")
public func getnotic_macos_ax_bounds_for_range(_ location: Int64, _ length: Int64) -> UnsafeMutablePointer<CChar>? {
    guard AXIsProcessTrusted(), let app = NSWorkspace.shared.frontmostApplication else { return nil }
    let appElement = AXUIElementCreateApplication(app.processIdentifier)
    var focused: CFTypeRef?
    guard AXUIElementCopyAttributeValue(appElement, kAXFocusedUIElementAttribute as CFString, &focused) == .success, let focused else { return nil }
    var range = CFRange(location: CFIndex(location), length: CFIndex(length))
    guard let parameter = AXValueCreate(.cfRange, &range) else { return nil }
    var raw: CFTypeRef?
    guard AXUIElementCopyParameterizedAttributeValue(unsafeBitCast(focused, to: AXUIElement.self), kAXBoundsForRangeParameterizedAttribute as CFString, parameter, &raw) == .success, let raw else { return nil }
    var rect = CGRect.zero
    guard AXValueGetValue(unsafeBitCast(raw, to: AXValue.self), .cgRect, &rect) else { return nil }
    return copyCString("{\"x\":\(rect.origin.x),\"y\":\(rect.origin.y),\"width\":\(rect.size.width),\"height\":\(rect.size.height)}")
}

@_cdecl("getnotic_macos_request_notifications")
public func getnotic_macos_request_notifications() {
    UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
}

@_cdecl("getnotic_macos_screen_recording_granted")
public func getnotic_macos_screen_recording_granted() -> Bool {
    CGPreflightScreenCaptureAccess()
}

@_cdecl("getnotic_macos_screen_capturekit_available")
public func getnotic_macos_screen_capturekit_available() -> Bool {
    if #available(macOS 13.0, *) {
        return true
    }
    return false
}

@_cdecl("getnotic_macos_screen_capturekit_has_content")
public func getnotic_macos_screen_capturekit_has_content() -> Bool {
    if #available(macOS 13.0, *) {
        let semaphore = DispatchSemaphore(value: 0)
        var available = false
        Task {
            if let content = try? await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true) {
                available = !content.displays.isEmpty
            }
            semaphore.signal()
        }
        _ = semaphore.wait(timeout: .now() + 5)
        return available
    }
    return false
}

@_cdecl("getnotic_macos_request_screen_recording")
public func getnotic_macos_request_screen_recording() -> Bool {
    CGRequestScreenCaptureAccess()
}

@_cdecl("getnotic_macos_focused_window_id")
public func getnotic_macos_focused_window_id() -> UInt32 {
    guard let app = NSWorkspace.shared.frontmostApplication else { return 0 }
    guard let windows = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID)
            as? [[String: Any]] else { return 0 }
    for window in windows {
        guard let owner = window[kCGWindowOwnerPID as String] as? Int,
              owner == Int(app.processIdentifier),
              let layer = window[kCGWindowLayer as String] as? Int,
              layer == 0,
              let number = window[kCGWindowNumber as String] as? UInt32 else { continue }
        return number
    }
    return 0
}

@_cdecl("getnotic_macos_capture_window_png")
public func getnotic_macos_capture_window_png(
    _ windowID: UInt32,
    _ bytes: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>,
    _ length: UnsafeMutablePointer<Int>
) -> Bool {
    guard windowID != 0,
          let image = CGWindowListCreateImage(
            .null,
            .optionIncludingWindow,
            CGWindowID(windowID),
            [.bestResolution, .boundsIgnoreFraming]
          ),
          let data = CFDataCreateMutable(nil, 0),
          let destination = CGImageDestinationCreateWithData(data, "public.png" as CFString, 1, nil) else {
        return false
    }
    CGImageDestinationAddImage(destination, image, nil)
    guard CGImageDestinationFinalize(destination), let source = CFDataGetBytePtr(data) else { return false }
    let count = CFDataGetLength(data)
    let output = UnsafeMutablePointer<UInt8>.allocate(capacity: count)
    output.initialize(from: source, count: count)
    bytes.pointee = output
    length.pointee = count
    return true
}

@_cdecl("getnotic_macos_free_bytes")
public func getnotic_macos_free_bytes(_ bytes: UnsafeMutablePointer<UInt8>?) {
    bytes?.deallocate()
}

@_cdecl("getnotic_macos_free_string")
public func getnotic_macos_free_string(_ value: UnsafeMutablePointer<CChar>?) {
    guard let value else { return }
    value.deallocate()
}

private func copyCString(_ value: String?) -> UnsafeMutablePointer<CChar>? {
    guard let value else { return nil }
    let bytes = Array(value.utf8) + [0]
    let result = UnsafeMutablePointer<CChar>.allocate(capacity: bytes.count)
    bytes.withUnsafeBytes { raw in
        result.initialize(from: raw.bindMemory(to: CChar.self).baseAddress!, count: bytes.count)
    }
    return result
}

private func stringAttribute(_ element: AXUIElement, _ attribute: String) -> String? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, attribute as CFString, &value) == .success else {
        return nil
    }
    return value as? String
}

private func collectText(
    _ element: AXUIElement,
    parts: inout [String],
    seen: inout Set<String>,
    nodes: Int
) {
    guard nodes < 320, parts.joined().count < 24_000 else { return }
    for attribute in [kAXValueAttribute, kAXTitleAttribute, kAXDescriptionAttribute] {
        guard let raw = stringAttribute(element, attribute), !raw.isEmpty,
              raw.count <= 8_000, seen.insert(raw).inserted else { continue }
        parts.append(raw)
    }
    var children: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, kAXChildrenAttribute as CFString, &children) == .success,
          let array = children as? [AXUIElement] else { return }
    for child in array {
        collectText(child, parts: &parts, seen: &seen, nodes: nodes + 1)
        if parts.joined().count >= 24_000 { return }
    }
}

// MARK: - Network reachability (NWPathMonitor)

private final class NetworkWatch {
    static let shared = NetworkWatch()
    private let monitor = NWPathMonitor()
    private let lock = NSLock()
    private var status: Int32 = -1
    private init() {
        monitor.pathUpdateHandler = { [weak self] path in
            guard let self else { return }
            self.lock.lock()
            self.status = path.status == .satisfied ? 1 : 0
            self.lock.unlock()
        }
        monitor.start(queue: DispatchQueue(label: "com.getnotic.network"))
    }
    func current() -> Int32 {
        lock.lock(); defer { lock.unlock() }
        return status
    }
}

/// 1 online, 0 offline, -1 until the first path update arrives.
@_cdecl("getnotic_macos_network_status")
public func getnotic_macos_network_status() -> Int32 {
    NetworkWatch.shared.current()
}
