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

// The quota notice overlays the terminal error panel. Match a heading and
// its sibling action together so we never press a Retry in conversation history.
private func panelAction(_ page: AXUIElement, heading: String, action: String) -> AXUIElement? {
    func named(_ node: AXUIElement, _ label: String) -> Bool {
        ["AXValue", "AXTitle", "AXDescription"].contains { value(node, $0) as? String == label }
    }
    guard let label = find(page, matching: { node in
        value(node, "AXRole") as? String == "AXStaticText" && named(node, heading)
    }) else { return nil }
    var group = label
    // Chromium may expose a wrapper around the heading or button row.
    for _ in 0..<3 {
        guard let parent = value(group, "AXParent"), CFGetTypeID(parent) == AXUIElementGetTypeID(),
              !CFEqual(parent, page) else { break }
        group = parent as! AXUIElement
        if let button = find(group, matching: { node in
            value(node, "AXRole") as? String == "AXButton" && named(node, action)
        }) { return button }
    }
    return nil
}

private let recoveryLock = NSLock()
private var prepared: [String: String] = [:]

// Chromium can acknowledge AX text edits without changing the composer.
// Direct keyboard events only to the verified editor in the target process.
@_cdecl("cockpit_resume_antigravity_desktop")
public func resumeAntigravityDesktop(_ thread: UnsafePointer<CChar>, _ message: UnsafePointer<CChar>, _ preferRetry: Bool,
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
              var editor = control(page, "AXTextArea", "Message input") else { continue }
        func press(_ button: AXUIElement) -> Bool {
            guard matches(page) else { return false }
            return clickVerifiedDesktopButton(button, in: app) ||
                AXUIElementPerformAction(button, kAXPressAction as CFString) == .success
        }
        func focused() -> Bool {
            guard app.isActive, matches(page),
                  let current = value(application, "AXFocusedUIElement") else { return false }
            return CFEqual(current, editor)
        }
        // Chromium exposes an empty contenteditable as either "" or one newline.
        func empty() -> Bool {
            let current = value(editor, "AXValue") as? String
            return current == "" || current == "\n"
        }
        func hasPrompt() -> Bool {
            let current = value(editor, "AXValue") as? String
            return current == prompt || current == prompt + "\n"
        }
        guard empty() || (hasPrompt() && prepared[path] == prompt) else { return 3 }
        guard eligible(context), matches(page) else { return 4 }
        app.activate(options: [])
        AXUIElementPerformAction(window, kAXRaiseAction as CFString)
        if preferRetry && empty() {
            if let dismiss = panelAction(page, heading: "Baseline model quota reached", action: "Dismiss") {
                guard eligible(context), matches(page), empty() else { return 4 }
                guard press(dismiss) else { return 5 }
                // Rendering the uncovered panel may replace the editor node.
                for _ in 0..<20 {
                    if panelAction(page, heading: "Agent terminated due to error", action: "Retry") != nil { break }
                    Thread.sleep(forTimeInterval: 0.1)
                }
                guard matches(page), let current = control(page, "AXTextArea", "Message input") else { return 4 }
                editor = current
                guard empty() else { return 3 }
                guard panelAction(page, heading: "Baseline model quota reached", action: "Dismiss") == nil else { return 5 }
            }
            if let retry = panelAction(page, heading: "Agent terminated due to error", action: "Retry") {
                guard eligible(context), matches(page), empty() else { return 4 }
                return press(retry) ? 6 : 5
            }
        }
        if empty() {
            guard let send = control(page, "AXButton", "Send message"),
                  value(send, "AXEnabled") as? Bool == false,
                  empty() else { return 3 }
            guard matches(page), empty() else { return 3 }
            prepared[path] = prompt
            AXUIElementSetAttributeValue(editor, "AXFocused" as CFString, kCFBooleanTrue)
            Thread.sleep(forTimeInterval: 0.2)
            guard focused(), empty() else { return 3 }
            guard !prompt.contains(where: { $0.isNewline }) else { return 5 }
            for character in prompt {
                guard focused() else { return 4 }
                let units = Array(String(character).utf16)
                for down in [true, false] {
                    guard let key = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: down) else { return 5 }
                    key.flags = []
                    key.keyboardSetUnicodeString(stringLength: units.count, unicodeString: units)
                    key.postToPid(app.processIdentifier)
                }
            }
        }
        for _ in 0..<20 {
            Thread.sleep(forTimeInterval: 0.1)
            guard matches(page) else { return 4 }
            guard let send = control(page, "AXButton", "Send message"),
                  value(send, "AXEnabled") as? Bool == true, hasPrompt() else { continue }
            guard eligible(context), matches(page), hasPrompt() else { return 4 }
            guard press(send) else { return 5 }
            prepared.removeValue(forKey: path)
            return 0
        }
        return 5
    }
    return 1
}
