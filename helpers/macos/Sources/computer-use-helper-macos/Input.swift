//
//  Input.swift — mouse, keyboard, text, clipboard via CGEvent.
//

import Foundation
import AppKit
import ApplicationServices
import CoreGraphics

/// ANSI/US virtual key codes (the layout the helper assumes for chords).
let keyCodeTable: [String: CGKeyCode] = [
    "a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7, "c": 8, "v": 9,
    "b": 11, "q": 12, "w": 13, "e": 14, "r": 15, "y": 16, "t": 17,
    "1": 18, "2": 19, "3": 20, "4": 21, "6": 22, "5": 23, "=": 24, "9": 25, "7": 26,
    "-": 27, "8": 28, "0": 29, "]": 30, "o": 31, "u": 32, "[": 33, "i": 34, "p": 35,
    "return": 36, "enter": 36, "l": 37, "j": 38, "'": 39, "k": 40, ";": 41, "\\": 42,
    ",": 43, "/": 44, "n": 45, "m": 46, ".": 47, "tab": 48, "space": 49, "`": 50,
    "backspace": 51, "delete": 51, "escape": 53, "esc": 53,
    "capslock": 57, "forwarddelete": 117,
    "left": 123, "right": 124, "down": 125, "up": 126,
    "home": 115, "end": 119, "pageup": 116, "pagedown": 121,
    "f1": 122, "f2": 120, "f3": 99, "f4": 118, "f5": 96, "f6": 97, "f7": 98, "f8": 100,
    "f9": 101, "f10": 109, "f11": 103, "f12": 111,
]

func parseChord(_ chord: String) throws -> (flags: CGEventFlags, code: CGKeyCode) {
    let parts = chord
        .split(separator: "+", omittingEmptySubsequences: true)
        .map { $0.trimmingCharacters(in: .whitespaces).lowercased() }
    guard !parts.isEmpty else { throw HelperError("empty key chord") }
    var flags: CGEventFlags = []
    var keyName: String?
    for (i, p) in parts.enumerated() {
        let isLast = i == parts.count - 1
        switch p {
        case "ctrl", "control", "control_l":
            flags.insert(.maskControl)
        case "shift", "shift_l", "shift_r":
            flags.insert(.maskShift)
        case "alt", "option", "opt", "alt_l":
            flags.insert(.maskAlternate)
        case "cmd", "command", "meta", "super", "super_l", "win":
            flags.insert(.maskCommand)
        default:
            if isLast { keyName = p } else { throw HelperError("press_key: unknown modifier \"\(p)\"") }
        }
    }
    guard let name = keyName else { throw HelperError("press_key: no key in chord \"\(chord)\"") }
    guard let code = keyCodeTable[name] else { throw HelperError("press_key: unsupported key \"\(name)\"") }
    return (flags, code)
}

func postKeyEvent(code: CGKeyCode, down: Bool, flags: CGEventFlags) {
    if let e = CGEvent(keyboardEventSource: CGEventSource(stateID: .hidSystemState), virtualKey: code, keyDown: down) {
        e.flags = flags
        e.post(tap: .cghidEventTap)
    }
}

func pressKey(_ chord: String, durationMs: Double? = nil) throws -> Any {
    let (flags, code) = try parseChord(chord)
    postKeyEvent(code: code, down: true, flags: flags)
    if let d = durationMs, d > 0 { Thread.sleep(forTimeInterval: min(d, 5000) / 1000.0) }
    postKeyEvent(code: code, down: false, flags: flags)
    return NSNull()
}

var heldKeys: [String: (CGEventFlags, CGKeyCode)] = [:]

func keyDown(_ chord: String) throws -> Any {
    let (flags, code) = try parseChord(chord)
    postKeyEvent(code: code, down: true, flags: flags)
    heldKeys[chord.lowercased()] = (flags, code)
    return NSNull()
}

func keyUp(_ chord: String) throws -> Any {
    let (flags, code) = try parseChord(chord)
    postKeyEvent(code: code, down: false, flags: flags)
    heldKeys.removeValue(forKey: chord.lowercased())
    return NSNull()
}

// MARK: - pointer

func currentPointer() -> CGPoint {
    CGEvent(source: nil)?.location ?? .zero
}

func windowOrigin(_ win: [String: Any]) -> CGPoint {
    CGPoint(x: num(win, "x") ?? 0, y: num(win, "y") ?? 0)
}

/// Resolve the target point for a pointer action (element → center,
/// window-relative x/y → desktop, or absolute desktop x/y).
func resolvePoint(_ input: [String: Any]) throws -> CGPoint {
    if let elId = input["element_id"] as? String {
        guard let c = elementCenter(elId) else {
            throw HelperError("element_id \(elId) not found; call get_window_state first")
        }
        return c
    }
    if let x = num(input, "x"), let y = num(input, "y") {
        var p = CGPoint(x: x, y: y)
        if let win = inputWindow(input) {
            let o = windowOrigin(win)
            p.x += o.x
            p.y += o.y
        }
        return p
    }
    return currentPointer()
}

func mouseButton(_ name: String?) -> (down: CGEventType, up: CGEventType, button: CGMouseButton) {
    switch (name ?? "left").lowercased() {
    case "right", "r": return (.rightMouseDown, .rightMouseUp, .right)
    case "middle", "m": return (.otherMouseDown, .otherMouseUp, .center)
    default: return (.leftMouseDown, .leftMouseUp, .left)
    }
}

func postMouse(_ type: CGEventType, at p: CGPoint, button: CGMouseButton, clickState: Int64 = 1) {
    if let e = CGEvent(mouseEventSource: CGEventSource(stateID: .hidSystemState), mouseType: type, mouseCursorPosition: p, mouseButton: button) {
        e.setIntegerValueField(.mouseEventClickState, value: clickState)
        e.post(tap: .cghidEventTap)
    }
}

func doMove(_ input: [String: Any]) throws -> Any {
    let p = try resolvePoint(input)
    CGWarpMouseCursorPosition(p)
    postMouse(.mouseMoved, at: p, button: .left, clickState: 0)
    return NSNull()
}

func doMoveRelative(_ input: [String: Any]) throws -> Any {
    let dx = num(input, "dx") ?? 0
    let dy = num(input, "dy") ?? 0
    let cur = currentPointer()
    let p = CGPoint(x: cur.x + dx, y: cur.y + dy)
    CGWarpMouseCursorPosition(p)
    postMouse(.mouseMoved, at: p, button: .left, clickState: 0)
    return NSNull()
}

func doClick(_ input: [String: Any]) throws -> Any {
    // Prefer the element's accessibility press when only an element_id is given.
    if let elId = input["element_id"] as? String, num(input, "x") == nil {
        if let el = axElementMap[elId] {
            let err = AXUIElementPerformAction(el, kAXPressAction as CFString)
            if err == .success { return NSNull() }
        }
    }
    let p = try resolvePoint(input)
    let (down, up, button) = mouseButton(input["mouse_button"] as? String)
    let count = max(1, intVal(input, "click_count") ?? 1)
    let holdMs = num(input, "duration") ?? 0
    for i in 1...count {
        postMouse(down, at: p, button: button, clickState: Int64(i))
        if holdMs > 0 { Thread.sleep(forTimeInterval: min(holdMs, 5000) / 1000.0) }
        postMouse(up, at: p, button: button, clickState: Int64(i))
        Thread.sleep(forTimeInterval: 0.02)
    }
    return NSNull()
}

func doDrag(_ input: [String: Any]) throws -> Any {
    guard let path = input["path"] as? [[String: Any]], path.count >= 2 else {
        throw HelperError("drag: path with at least two points is required")
    }
    let offset = inputWindow(input).map { windowOrigin($0) } ?? .zero
    func pt(_ i: Int) -> CGPoint {
        CGPoint(x: (num(path[i], "x") ?? 0) + offset.x, y: (num(path[i], "y") ?? 0) + offset.y)
    }
    let start = pt(0)
    postMouse(.leftMouseDown, at: start, button: .left)
    for i in 1..<path.count {
        let p = pt(i)
        if let e = CGEvent(mouseEventSource: CGEventSource(stateID: .hidSystemState), mouseType: .leftMouseDragged, mouseCursorPosition: p, mouseButton: .left) {
            e.post(tap: .cghidEventTap)
        }
        Thread.sleep(forTimeInterval: 0.012)
    }
    postMouse(.leftMouseUp, at: pt(path.count - 1), button: .left)
    return NSNull()
}

func doScroll(_ input: [String: Any]) throws -> Any {
    if let x = num(input, "x"), let y = num(input, "y") {
        var p = CGPoint(x: x, y: y)
        if let win = inputWindow(input) {
            let o = windowOrigin(win)
            p.x += o.x
            p.y += o.y
        }
        CGWarpMouseCursorPosition(p)
    }
    let pixels = num(input, "pixels") ?? 240
    let dir = ((input["direction"] as? String) ?? "down").lowercased()
    var dy: Int32 = 0
    var dx: Int32 = 0
    switch dir {
    case "down", "d": dy = Int32(-pixels)
    case "up", "u": dy = Int32(pixels)
    case "right", "r": dx = Int32(-pixels)
    case "left", "l": dx = Int32(pixels)
    default: throw HelperError("scroll: direction must be up|down|left|right")
    }
    if let e = CGEvent(scrollWheelEvent2Source: CGEventSource(stateID: .hidSystemState), units: .pixel, wheelCount: 2, wheel1: dy, wheel2: dx, wheel3: 0) {
        e.post(tap: .cghidEventTap)
    }
    return NSNull()
}

// MARK: - text + clipboard

func typeText(_ text: String, elementId: String?, windowId: Int?) throws -> Any {
    if let elId = elementId, let el = axElementMap[elId] {
        AXUIElementSetAttributeValue(el, kAXFocusedAttribute as CFString, kCFBooleanTrue)
        // If the element exposes a settable value, set it directly (most reliable).
        if axString(el, kAXRoleAttribute as String) == "AXTextField" || axString(el, kAXRoleAttribute as String) == "AXTextArea" {
            if let current = axAttr(el, kAXValueAttribute as String), current is String {
                let set = AXUIElementSetAttributeValue(el, kAXValueAttribute as CFString, text as CFString)
                if set == .success { return NSNull() }
            }
        }
    }
    let pb = NSPasteboard.general
    let old = pb.string(forType: .string)
    pb.clearContents()
    pb.setString(text, forType: .string)
    postKeyEvent(code: 9, down: true, flags: .maskCommand)   // Cmd+V
    postKeyEvent(code: 9, down: false, flags: .maskCommand)
    Thread.sleep(forTimeInterval: 0.25)
    if let old = old {
        pb.clearContents()
        pb.setString(old, forType: .string)
    } else {
        pb.clearContents()
    }
    return NSNull()
}

func clipboardRead() throws -> Any {
    return NSPasteboard.general.string(forType: .string) ?? ""
}

func clipboardWrite(_ handle: String) throws -> Any {
    let pb = NSPasteboard.general
    pb.clearContents()
    pb.setString(handle, forType: .string)
    postKeyEvent(code: 9, down: true, flags: .maskCommand)   // Cmd+V
    postKeyEvent(code: 9, down: false, flags: .maskCommand)
    return NSNull()
}
