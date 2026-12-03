import AppKit
import ApplicationServices

private func value(_ node: AXUIElement, _ key: String) -> CFTypeRef? {
    var result: CFTypeRef?
    guard AXUIElementCopyAttributeValue(node, key as CFString, &result) == .success else { return nil }
    return result
}

private func find(_ root: AXUIElement, matching: (AXUIElement) -> Bool) -> AXUIElement? {
    var pending = [root]
    var remaining = 10000
    while let node = pending.popLast(), remaining > 0 {
        remaining -= 1
        if matching(node) { return node }
        pending.append(contentsOf: value(node, "AXChildren") as? [AXUIElement] ?? [])
    }
    return nil
}

private let recoveryLock = NSLock()
private var prepared: [String: String] = [:]

// Address a specific chat and its own controls. Never type into the focused
// window or use the clipboard, which may belong to another conversation.
@_cdecl("cockpit_resume_antigravity_desktop")
public func resumeAntigravityDesktop(_ thread: UnsafePointer<CChar>, _ message: UnsafePointer<CChar>,
                                     _ context: UnsafeRawPointer,
                                     _ eligible: @convention(c) (UnsafeRawPointer) -> Bool) -> Int32 {
    guard recoveryLock.try() else { return 4 }
    defer { recoveryLock.unlock() }
    guard AXIsProcessTrusted() else { return 2 }
    guard let app = NSRunningApplication.runningApplications(withBundleIdentifier: "com.google.antigravity").first else { return 1 }
    let path = "/c/" + String(cString: thread)
    let prompt = String(cString: message)
    let application = AXUIElementCreateApplication(app.processIdentifier)
    AXUIElementSetMessagingTimeout(application, 1)
    AXUIElementSetAttributeValue(application, "AXEnhancedUserInterface" as CFString, kCFBooleanTrue)
    AXUIElementSetAttributeValue(application, "AXManualAccessibility" as CFString, kCFBooleanTrue)
    func matches(_ node: AXUIElement) -> Bool {
        value(node, "AXRole") as? String == "AXWebArea" && (value(node, "AXURL") as? URL)?.path == path
    }
    func control(_ page: AXUIElement, _ role: String, _ label: String) -> AXUIElement? {
        find(page) { value($0, "AXRole") as? String == role && value($0, "AXDescription") as? String == label }
    }
    for window in value(application, "AXWindows") as? [AXUIElement] ?? [] {
        guard let page = find(window, matching: matches),
              let editor = control(page, "AXTextArea", "Message input"),
              let text = value(editor, "AXValue") as? String else { continue }
        guard text.isEmpty || (text == prompt && prepared[path] == prompt) else { return 3 }
        guard eligible(context), matches(page) else { return 4 }
        if text.isEmpty {
            guard let send = control(page, "AXButton", "Send message"),
                  value(send, "AXEnabled") as? Bool == false,
                  value(editor, "AXValue") as? String == "" else { return 3 }
            app.activate(options: [])
            AXUIElementPerformAction(window, kAXRaiseAction as CFString)
            guard matches(page), value(editor, "AXValue") as? String == "" else { return 3 }
            prepared[path] = prompt
            AXUIElementSetAttributeValue(editor, "AXFocused" as CFString, kCFBooleanTrue)
            if AXUIElementSetAttributeValue(editor, "AXSelectedText" as CFString, prompt as CFString) != .success,
               matches(page), value(editor, "AXValue") as? String == "" {
                AXUIElementSetAttributeValue(editor, "AXValue" as CFString, prompt as CFString)
            }
        }
        for _ in 0..<20 {
            Thread.sleep(forTimeInterval: 0.1)
            guard matches(page) else { return 4 }
            guard let send = control(page, "AXButton", "Send message"),
                  value(send, "AXEnabled") as? Bool == true,
                  value(editor, "AXValue") as? String == prompt else { continue }
            guard eligible(context), matches(page), value(editor, "AXValue") as? String == prompt else { return 4 }
            guard AXUIElementPerformAction(send, kAXPressAction as CFString) == .success else { return 5 }
            prepared.removeValue(forKey: path)
            return 0
        }
        return 5
    }
    return 1
}
