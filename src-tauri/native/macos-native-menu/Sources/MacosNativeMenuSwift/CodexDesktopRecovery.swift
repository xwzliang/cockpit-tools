import AppKit
import ApplicationServices

private func attribute(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success else { return nil }
    return value
}

private func elementAttribute(_ element: AXUIElement, _ name: String) -> AXUIElement? {
    guard let value = attribute(element, name), CFGetTypeID(value) == AXUIElementGetTypeID() else { return nil }
    return (value as! AXUIElement)
}

private func children(_ element: AXUIElement) -> [AXUIElement] {
    attribute(element, "AXChildren") as? [AXUIElement] ?? []
}

private func composer(in window: AXUIElement) -> AXUIElement? {
    var pending = [window]
    var visited = 0
    while let item = pending.popLast(), visited < 10000 {
        visited += 1
        if attribute(item, "AXRole") as? String == "AXTextArea",
           let classes = attribute(item, "AXDOMClassList") as? [String],
           classes.contains("ProseMirror") { return item }
        pending.append(contentsOf: children(item))
    }
    return nil
}

// Chromium includes the visible placeholder (and sometimes a trailing newline)
// in AXValue. Only accept it when every editor child belongs to the placeholder.
private func isEmptyComposer(_ editor: AXUIElement) -> Bool {
    guard let text = attribute(editor, "AXValue") as? String else { return false }
    if text.isEmpty { return true }
    let nodes = children(editor)
    return !nodes.isEmpty && nodes.allSatisfy { node in
        (attribute(node, "AXDOMClassList") as? [String])?.contains("placeholder") == true
    }
}

private func sendButton(in editor: AXUIElement) -> AXUIElement? {
    guard let parent = elementAttribute(editor, "AXParent") else { return nil }
    return children(parent).first { node in
        let label = (attribute(node, "AXDescription") as? String ?? "").lowercased()
        return attribute(node, "AXRole") as? String == "AXButton"
            && ["send", "send message", "send prompt", "发送", "发送消息", "傳送", "傳送訊息"].contains(label)
            && attribute(node, "AXEnabled") as? Bool == true
    }
}

private func hasRecoveryText(_ editor: AXUIElement, _ prompt: String) -> Bool {
    let text = attribute(editor, "AXValue") as? String
    return text == prompt || text == prompt + "\n"
}

// Chromium may acknowledge AXPress without delivering the pointer sequence
// used by the composer. Hit-test the visible Send button before the real click.
private func sendPoint(_ button: AXUIElement) -> CGPoint? {
    guard let pos = attribute(button, "AXPosition"), CFGetTypeID(pos) == AXValueGetTypeID(),
          let size = attribute(button, "AXSize"), CFGetTypeID(size) == AXValueGetTypeID() else { return nil }
    var origin = CGPoint.zero
    var dimensions = CGSize.zero
    guard AXValueGetValue(pos as! AXValue, .cgPoint, &origin),
          AXValueGetValue(size as! AXValue, .cgSize, &dimensions),
          dimensions.width > 0, dimensions.height > 0 else { return nil }
    let center = CGPoint(x: origin.x + dimensions.width / 2, y: origin.y + dimensions.height / 2)
    var hit: AXUIElement?
    guard AXUIElementCopyElementAtPosition(AXUIElementCreateSystemWide(), Float(center.x),
                                            Float(center.y), &hit) == .success else { return nil }
    while let element = hit {
        if CFEqual(element, button) { return center }
        hit = elementAttribute(element, "AXParent")
    }
    return nil
}

func clickVerifiedDesktopButton(_ button: AXUIElement, in app: NSRunningApplication) -> Bool {
    guard app.isActive, let point = sendPoint(button),
          let down = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: point, mouseButton: .left),
          let up = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: point, mouseButton: .left)
    else { return false }
    down.setIntegerValueField(.mouseEventClickState, value: 1)
    up.setIntegerValueField(.mouseEventClickState, value: 1)
    down.post(tap: .cghidEventTap)
    Thread.sleep(forTimeInterval: 0.05)
    up.post(tap: .cghidEventTap)
    return true
}

// Use the desktop's Copy Chat Deep Link command to verify the actual selection.
// Restore all clipboard formats if the command still owns the clipboard.
private func selectedChat(_ id: UUID, in app: NSRunningApplication) -> Bool {
    guard app.isActive else { return false }
    let board = NSPasteboard.general
    let before = board.changeCount
    let original = board.pasteboardItems ?? []
    var saved: [NSPasteboardItem] = []
    for item in original {
        let copy = NSPasteboardItem()
        for type in item.types {
            guard let data = item.data(forType: type), copy.setData(data, forType: type) else { return false }
        }
        saved.append(copy)
    }
    guard board.changeCount == before else { return false }
    for down in [true, false] {
        guard let key = CGEvent(keyboardEventSource: nil, virtualKey: 37, keyDown: down) else { return false }
        key.flags = [.maskCommand, .maskAlternate]
        key.postToPid(app.processIdentifier)
    }
    let deadline = Date().addingTimeInterval(1.2)
    while board.changeCount == before && Date() < deadline { Thread.sleep(forTimeInterval: 0.03) }
    let after = board.changeCount
    guard after != before, let text = board.string(forType: .string),
          let link = URLComponents(string: text), link.scheme == "codex", link.host == "threads",
          let copied = UUID(uuidString: String(link.path.dropFirst())) else { return false }
    if board.changeCount == after {
        board.clearContents()
        if !saved.isEmpty { board.writeObjects(saved) }
    }
    return app.isActive && copied == id
}

private let recoveryMutex = NSLock()
private var requestedAccessibility = false

func desktopWaitFailure(identified: Bool, sawComposer: Bool) -> Int32 {
    if !identified { return 4 }
    return sawComposer ? 5 : 9
}

// Chromium keeps web contents out of the AX tree until an AT opts in or
// queries a point inside the window. Match Antigravity's opt-in and nudge
// lazy hit-test accessibility when the focused window exposes no composer.
private func enableChromiumAccessibility(_ application: AXUIElement) {
    AXUIElementSetAttributeValue(application, "AXEnhancedUserInterface" as CFString, kCFBooleanTrue)
    AXUIElementSetAttributeValue(application, "AXManualAccessibility" as CFString, kCFBooleanTrue)
}

private func nudgeChromiumAccessibility(_ application: AXUIElement, in window: AXUIElement) {
    guard let pos = attribute(window, "AXPosition"), CFGetTypeID(pos) == AXValueGetTypeID(),
          let size = attribute(window, "AXSize"), CFGetTypeID(size) == AXValueGetTypeID() else { return }
    var origin = CGPoint.zero
    var dimensions = CGSize.zero
    guard AXValueGetValue(pos as! AXValue, .cgPoint, &origin),
          AXValueGetValue(size as! AXValue, .cgSize, &dimensions),
          dimensions.width > 0, dimensions.height > 0 else { return }
    var hit: AXUIElement?
    _ = AXUIElementCopyElementAtPosition(
        application,
        Float(origin.x + dimensions.width / 2),
        Float(origin.y + dimensions.height / 2),
        &hit
    )
}

// Called off the main thread. The caller checks the failed turn before submission
// and verifies the new user turn in Codex history after the click.
@_cdecl("cockpit_resume_codex_desktop")
public func resumeCodexDesktop(_ pid: Int32, _ thread: UnsafePointer<CChar>,
                               _ message: UnsafePointer<CChar>, _ previous: UnsafePointer<CChar>?,
                               _ context: UnsafeRawPointer,
                               _ stillEligible: @convention(c) (UnsafeRawPointer) -> Bool) -> Int32 {
    guard recoveryMutex.try() else { return 1 }
    defer { recoveryMutex.unlock() }
    guard let id = UUID(uuidString: String(cString: thread)),
          let app = NSRunningApplication(processIdentifier: pid), app.bundleIdentifier == "com.openai.codex",
          let bundle = app.bundleURL else { return 1 }
    guard AXIsProcessTrusted() else {
        if !requestedAccessibility {
            requestedAccessibility = true
            _ = AXIsProcessTrustedWithOptions(["AXTrustedCheckOptionPrompt": true] as CFDictionary)
        }
        return 2
    }
    guard stillEligible(context) else { return 3 }
    let link = URL(string: "codex://threads/" + id.uuidString.lowercased())!
    let opened = DispatchSemaphore(value: 0)
    var openedPID: pid_t?
    let configuration = NSWorkspace.OpenConfiguration()
    configuration.activates = true
    NSWorkspace.shared.open([link], withApplicationAt: bundle, configuration: configuration) { instance, _ in
        openedPID = instance?.processIdentifier
        opened.signal()
    }
    guard opened.wait(timeout: .now() + 5) == .success, openedPID == pid else { return 4 }
    if !app.isActive {
        app.activate(options: [])
    }
    let application = AXUIElementCreateApplication(pid)
    AXUIElementSetMessagingTimeout(application, 1)
    enableChromiumAccessibility(application)
    let priorDraft = previous.map { String(cString: $0) }
    func available(_ editor: AXUIElement) -> Bool {
        if let priorDraft, hasRecoveryText(editor, priorDraft) { return true }
        return isEmptyComposer(editor) && sendButton(in: editor) == nil
    }
    let deadline = Date().addingTimeInterval(8)
    // Navigation and rendering complete separately. The app can already copy
    // the target link while the previous chat's editor is still on screen.
    var identified = false
    var sawComposer = false
    var editor: AXUIElement?
    var window: AXUIElement?
    while Date() < deadline {
        if !identified { identified = selectedChat(id, in: app) }
        if identified, let current = elementAttribute(application, "AXFocusedWindow") {
            if let candidate = composer(in: current) {
                sawComposer = true
                if available(candidate) {
                    Thread.sleep(forTimeInterval: 0.25)
                    if selectedChat(id, in: app),
                       elementAttribute(application, "AXFocusedWindow") == current,
                       let live = composer(in: current), live == candidate, available(live) {
                        window = current
                        editor = live
                        break
                    }
                }
            } else {
                enableChromiumAccessibility(application)
                nudgeChromiumAccessibility(application, in: current)
            }
        }
        Thread.sleep(forTimeInterval: 0.2)
    }
    guard let window, let editor else {
        return desktopWaitFailure(identified: identified, sawComposer: sawComposer)
    }
    guard app.isActive, elementAttribute(editor, "AXWindow") == window, available(editor) else { return 5 }
    guard stillEligible(context) else { return 3 }
    let prompt = String(cString: message)
    if !hasRecoveryText(editor, prompt) {
        guard AXUIElementSetAttributeValue(editor, kAXValueAttribute as CFString, prompt as CFString) == .success else { return 6 }
    }
    // Both inserting text and copying the deep link can replace Chromium AX
    // nodes. Resolve the clickable button after these operations, from the
    // same focused window and the editor containing our exact recovery text.
    let buttonDeadline = Date().addingTimeInterval(10)
    var verifiedDraft = false
    while Date() < buttonDeadline {
        guard app.isActive, elementAttribute(application, "AXFocusedWindow") == window else { return 8 }
        if let live = composer(in: window), hasRecoveryText(live, prompt), sendButton(in: live) != nil {
            if !verifiedDraft {
                verifiedDraft = selectedChat(id, in: app)
                continue
            }
            guard stillEligible(context) else { return 3 }
            if let button = sendButton(in: live), hasRecoveryText(live, prompt), clickVerifiedDesktopButton(button, in: app) {
                return 0
            }
        } else {
            verifiedDraft = false
        }
        Thread.sleep(forTimeInterval: 0.12)
    }
    return 8

}
