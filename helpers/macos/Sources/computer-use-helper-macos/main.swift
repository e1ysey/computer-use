//
//  main.swift — computer-use-helper-macos
//
//  macOS backend for Computer Use. Speaks the same newline-delimited JSON command
//  protocol as the Linux helper (computer-use-helper-linux):
//
//      -> {"id": 1, "command": "list_windows", "input": {}}
//      <- {"id": 1, "ok": true, "output": [...], "error": null}
//
//  Commands: list_windows, get_window_state, get_screenshot, list_apps,
//  launch_app, activate_window, click, move, move_relative, drag, scroll,
//  press_key, key_down, key_up, type_text, type_characters, clipboard_read,
//  clipboard_write, clipboard_release, perform_secondary_action, permissions.
//
//  Requirements: macOS 12+, Accessibility permission (System Settings ->
//  Privacy & Security -> Accessibility) and Screen Recording permission for
//  screenshots. Run `computer-use-helper-macos permissions` to check.
//

import Foundation
import AppKit
import ApplicationServices

// MARK: - JSON line I/O

func writeLine(_ obj: [String: Any]) {
    if let data = try? JSONSerialization.data(withJSONObject: obj, options: []),
       let line = String(data: data, encoding: .utf8) {
        FileHandle.standardOutput.write((line + "\n").data(using: .utf8)!)
    }
}

func respondOK(_ id: Int, _ output: Any) {
    writeLine(["id": id, "ok": true, "output": output, "error": NSNull()])
}

func respondError(_ id: Int, _ message: String) {
    writeLine(["id": id, "ok": false, "output": NSNull(), "error": message])
}

func str(_ input: [String: Any], _ key: String) -> String? {
    input[key] as? String
}

func num(_ input: [String: Any], _ key: String) -> Double? {
    if let n = input[key] as? NSNumber { return n.doubleValue }
    if let s = input[key] as? String { return Double(s) }
    return nil
}

func intVal(_ input: [String: Any], _ key: String) -> Int? {
    if let n = input[key] as? NSNumber { return n.intValue }
    return nil
}

/// Extract the `window` sub-object (our canonical window record) from input.
func inputWindow(_ input: [String: Any]) -> [String: Any]? {
    input["window"] as? [String: Any]
}

// MARK: - Dispatch

func dispatch(id: Int, command: String, input: [String: Any]) {
    do {
        switch command {
        case "permissions":
            respondOK(id, permissionsReport())

        case "list_windows":
            respondOK(id, try listWindows())

        case "get_window_state":
            respondOK(id, try getWindowState(input))

        case "get_screenshot":
            respondOK(id, try getScreenshot(input))

        case "list_apps":
            respondOK(id, listApps())

        case "launch_app":
            guard let app = str(input, "app"), !app.isEmpty else { throw HelperError("launch_app: app is required") }
            respondOK(id, try launchApp(app))

        case "activate_window":
            guard let win = inputWindow(input), let wid = intVal(win, "id") else { throw HelperError("activate_window: window is required") }
            respondOK(id, try activateWindow(wid))

        case "click":
            respondOK(id, try doClick(input))

        case "move":
            respondOK(id, try doMove(input))

        case "move_relative":
            respondOK(id, try doMoveRelative(input))

        case "drag":
            respondOK(id, try doDrag(input))

        case "scroll":
            respondOK(id, try doScroll(input))

        case "press_key":
            guard let key = str(input, "key") else { throw HelperError("press_key: key is required") }
            respondOK(id, try pressKey(key, durationMs: num(input, "duration")))

        case "key_down":
            guard let key = str(input, "key") else { throw HelperError("key_down: key is required") }
            respondOK(id, try keyDown(key))

        case "key_up":
            guard let key = str(input, "key") else { throw HelperError("key_up: key is required") }
            respondOK(id, try keyUp(key))

        case "type_text", "type_characters":
            guard let text = str(input, "text") else { throw HelperError("type_text: text is required") }
            respondOK(id, try typeText(text, elementId: str(input, "element_id"), windowId: inputWindow(input).flatMap { intVal($0, "id") }))

        case "clipboard_read":
            respondOK(id, try clipboardRead())

        case "clipboard_write":
            guard let handle = str(input, "handle") else { throw HelperError("clipboard_write: handle is required") }
            respondOK(id, try clipboardWrite(handle))

        case "clipboard_release":
            respondOK(id, NSNull())

        case "perform_secondary_action":
            guard let el = str(input, "element_id"), let action = str(input, "action") else {
                throw HelperError("perform_secondary_action: element_id and action are required")
            }
            respondOK(id, try performSecondaryAction(elementId: el, action: action))

        default:
            respondError(id, "unknown command: \(command)")
        }
    } catch let e as HelperError {
        respondError(id, e.message)
    } catch {
        respondError(id, "\(error.localizedDescription)")
    }
}

struct HelperError: Error {
    let message: String
    init(_ m: String) { message = m }
}

// MARK: - main loop

setvbuf(stdout, nil, _IOLBF, 0)
FileHandle.standardError.write("computer-use-helper-macos ready\n".data(using: .utf8)!)

while let line = readLine(strippingNewline: true) {
    let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
    if trimmed.isEmpty { continue }
    guard let data = trimmed.data(using: .utf8),
          let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
          let id = intVal(obj, "id"),
          let command = obj["command"] as? String else {
        // Malformed requests cannot be correlated; emit a best-effort error with id 0.
        respondError(0, "invalid request")
        continue
    }
    let input = (obj["input"] as? [String: Any]) ?? [:]
    dispatch(id: id, command: command, input: input)
}
