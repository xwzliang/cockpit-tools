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

private let antigravityBundle = "com.google.antigravity"

func antigravityConversationID(_ url: URL?) -> UUID? {
    guard let url, ["https", "http"].contains(url.scheme?.lowercased() ?? ""),
          ["127.0.0.1", "localhost", "[::1]"].contains(url.host?.lowercased() ?? "") else { return nil }
    let parts = url.path.split(separator: "/")
    guard parts.count == 2, parts[0] == "c" else { return nil }
    return UUID(uuidString: String(parts[1]))
}

func antigravityEditorIsEmpty(_ text: String?) -> Bool {
    text == "" || text == "\n"
}

private func webURL(_ node: AXUIElement) -> URL? {
    if let url = value(node, "AXURL") as? URL { return url }
    return (value(node, "AXURL") as? String).flatMap(URL.init(string:))
}

private func namedControl(_ root: AXUIElement, _ role: String, _ label: String) -> AXUIElement? {
    find(root) {
        value($0, "AXRole") as? String == role &&
            (value($0, "AXDescription") as? String == label || value($0, "AXTitle") as? String == label)
    }
}

private func localWindows(_ application: AXUIElement) -> [AXUIElement] {
    (value(application, "AXWindows") as? [AXUIElement] ?? []).filter {
        !(value($0, "AXTitle") as? String ?? "").contains("(SSH:")
    }
}

private func selected(_ page: AXUIElement, _ id: UUID) -> Bool {
    value(page, "AXRole") as? String == "AXWebArea" && antigravityConversationID(webURL(page)) == id
}

private func runningDesktop() -> NSRunningApplication? {
    let workspace = NSWorkspace.shared
    if let app = NSRunningApplication.runningApplications(withBundleIdentifier: antigravityBundle).first,
       !localWindows(AXUIElementCreateApplication(app.processIdentifier)).isEmpty {
        return app
    }
    guard let bundle = workspace.urlForApplication(withBundleIdentifier: antigravityBundle) else { return nil }
    let ready = DispatchSemaphore(value: 0)
    workspace.openApplication(at: bundle, configuration: NSWorkspace.OpenConfiguration()) { _, _ in ready.signal() }
    guard ready.wait(timeout: .now() + 10) == .success else { return nil }
    return NSRunningApplication.runningApplications(withBundleIdentifier: antigravityBundle).first
}

// Search results expose titles, not conversation IDs. A result may only
// navigate. The destination URL must still match before any recovery action.
private func searchConversation(_ title: String, page: AXUIElement, app: NSRunningApplication,
                                eligible: () -> Bool) -> Bool {
    guard !title.isEmpty, let search = namedControl(page, "AXButton", "Search Conversations"),
          eligible(), AXUIElementPerformAction(search, kAXPressAction as CFString) == .success else { return false }
    func searchField() -> AXUIElement? {
        find(page) {
            value($0, "AXRole") as? String == "AXComboBox" &&
                value($0, "AXPlaceholderValue") as? String == "Search for conversations..."
        }
    }
    var entered = false
    for _ in 0..<24 {
        Thread.sleep(forTimeInterval: 0.125)
        guard eligible() else { break }
        guard let field = searchField() else { continue }
        if !entered {
            guard (value(field, "AXValue") as? String ?? "").isEmpty else { return false }
            entered = AXUIElementSetAttributeValue(field, "AXValue" as CFString, title as CFString) == .success
            continue
        }
        guard value(field, "AXValue") as? String == title else { return false }
        guard let result = find(page, matching: {
            value($0, "AXRole") as? String == "AXStaticText" &&
                (value($0, "AXValue") as? String == title || value($0, "AXTitle") as? String == title)
        }) else { continue }
        guard eligible() else { break }
        if clickVerifiedDesktopButton(result, in: app) { return true }
        if AXUIElementPerformAction(result, kAXPressAction as CFString) == .success { return true }
    }
    // Close only our own unchanged search, never a user-edited query.
    if app.isActive, let field = searchField(), value(field, "AXValue") as? String == title {
        for down in [true, false] {
            CGEvent(keyboardEventSource: nil, virtualKey: 53, keyDown: down)?.postToPid(app.processIdentifier)
        }
    }
    return false
}

// Navigation has no submission capability. A sidebar link is only a navigation
// hint. The caller must independently verify the resulting web area and error.
func selectAntigravityConversation(_ id: UUID, title: String = "", in app: NSRunningApplication,
                                   eligible: () -> Bool) -> Bool {
    let application = AXUIElementCreateApplication(app.processIdentifier)
    AXUIElementSetMessagingTimeout(application, 1)
    AXUIElementSetAttributeValue(application, "AXEnhancedUserInterface" as CFString, kCFBooleanTrue)
    AXUIElementSetAttributeValue(application, "AXManualAccessibility" as CFString, kCFBooleanTrue)
    let deadline = Date().addingTimeInterval(12)
    var navigated = false
    while Date() < deadline && eligible() {
        let windows = localWindows(application)
        for window in windows {
            if let page = find(window, matching: { selected($0, id) }),
               namedControl(page, "AXTextArea", "Message input") != nil {
                // A single-page route may change before its controls are replaced.
                Thread.sleep(forTimeInterval: 0.25)
                if selected(page, id), eligible() { return true }
            }
        }
        if !navigated {
            for window in windows {
                guard let page = find(window, matching: {
                    value($0, "AXRole") as? String == "AXWebArea" && webURL($0)?.host != nil
                }) else { continue }
                let sidebar = find(page) { node in
                    value(node, "AXDescription") as? String == "Sidebar" ||
                        value(node, "AXTitle") as? String == "Sidebar"
                }
                let link = find(sidebar ?? page, matching: { node in
                    value(node, "AXRole") as? String == "AXLink" && antigravityConversationID(webURL(node)) == id
                })
                if let editor = namedControl(page, "AXTextArea", "Message input") {
                    guard antigravityEditorIsEmpty(value(editor, "AXValue") as? String) else { continue }
                }
                guard eligible() else { return false }
                guard link != nil || namedControl(page, "AXButton", "Search Conversations") != nil else { continue }
                app.activate(options: [])
                AXUIElementSetAttributeValue(window, "AXMinimized" as CFString, kCFBooleanFalse)
                AXUIElementPerformAction(window, kAXRaiseAction as CFString)
                if let link {
                    navigated = AXUIElementPerformAction(link, kAXPressAction as CFString) == .success
                        || clickVerifiedDesktopButton(link, in: app)
                } else {
                    navigated = searchConversation(title, page: page, app: app, eligible: eligible)
                }
                if !navigated { return false }
                break
            }
        }
        Thread.sleep(forTimeInterval: 0.2)
    }
    return false
}

private let recoveryLock = NSLock()
private var prepared: [String: String] = [:]

// Chromium can acknowledge AX text edits without changing the composer.
// Direct keyboard events only to the verified editor in the target process.
@_cdecl("cockpit_resume_antigravity_desktop")
public func resumeAntigravityDesktop(_ thread: UnsafePointer<CChar>, _ title: UnsafePointer<CChar>,
                                     _ message: UnsafePointer<CChar>, _ preferRetry: Bool,
                                     _ context: UnsafeRawPointer,
                                     _ eligible: @convention(c) (UnsafeRawPointer) -> Bool) -> Int32 {
    guard recoveryLock.try() else { return 4 }
    defer { recoveryLock.unlock() }
    guard AXIsProcessTrusted() else { return 2 }
    guard eligible(context), let id = UUID(uuidString: String(cString: thread)) else { return 4 }
    guard let app = runningDesktop(),
          selectAntigravityConversation(id, title: String(cString: title), in: app, eligible: { eligible(context) }) else { return 1 }
    let path = id.uuidString
    let prompt = String(cString: message)
    let application = AXUIElementCreateApplication(app.processIdentifier)
    func matches(_ node: AXUIElement) -> Bool { selected(node, id) }
    for window in localWindows(application) {
        guard let page = find(window, matching: matches),
              var editor = namedControl(page, "AXTextArea", "Message input") else { continue }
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
            antigravityEditorIsEmpty(value(editor, "AXValue") as? String)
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
                guard matches(page), let current = namedControl(page, "AXTextArea", "Message input") else { return 4 }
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
            guard let send = namedControl(page, "AXButton", "Send message"),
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
            guard let send = namedControl(page, "AXButton", "Send message"),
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
