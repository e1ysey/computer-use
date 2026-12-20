//
//  AXTree.swift — accessibility tree + secondary actions.
//
//  Element ids ("ax:1", "ax:2", …) are stable for the latest get_window_state
//  call, matching Computer Use's contract: ids go stale when the UI changes.
//

import Foundation
import AppKit
import ApplicationServices

var axElementMap: [String: AXUIElement] = [:]
var axNextId = 1

func axAttr(_ el: AXUIElement, _ attr: String) -> Any? {
    var value: CFTypeRef?
    let err = AXUIElementCopyAttributeValue(el, attr as CFString, &value)
    guard err == .success else { return nil }
    return value
}

func axString(_ el: AXUIElement, _ attr: String) -> String? {
    if let s = axAttr(el, attr) as? String { return s }
    return nil
}

func axBool(_ el: AXUIElement, _ attr: String) -> Bool? {
    if let n = axAttr(el, attr) as? NSNumber { return n.boolValue }
    return nil
}

func axActions(_ el: AXUIElement) -> [String] {
    var names: CFArray?
    let err = AXUIElementCopyActionNames(el, &names)
    guard err == .success, let arr = names as? [String] else { return [] }
    return arr
}

func axPoint(_ el: AXUIElement) -> CGPoint? {
    guard let v = axAttr(el, kAXPositionAttribute as String) else { return nil }
    var p = CGPoint.zero
    if CFGetTypeID(v as CFTypeRef) == AXValueGetTypeID(), AXValueGetValue(v as! AXValue, .cgPoint, &p) { return p }
    return nil
}

func axSize(_ el: AXUIElement) -> CGSize? {
    guard let v = axAttr(el, kAXSizeAttribute as String) else { return nil }
    var s = CGSize.zero
    if CFGetTypeID(v as CFTypeRef) == AXValueGetTypeID(), AXValueGetValue(v as! AXValue, .cgSize, &s) { return s }
    return nil
}

/// Center of an element in screen coordinates (used for clicks by element_id).
func elementCenter(_ id: String) -> CGPoint? {
    guard let el = axElementMap[id] else { return nil }
    if let p = axPoint(el), let s = axSize(el) {
        return CGPoint(x: p.x + s.width / 2, y: p.y + s.height / 2)
    }
    return nil
}

/// Map an AX role ("AXButton", "AXStaticText", …) to the cross-platform role
/// vocabulary the daemon expects (the same AT-SPI-style names the Linux helper
/// emits: "push button", "label", "entry", "menu item", …).
func normalizeRole(_ raw: String) -> String {
    switch raw {
    case "AXButton": return "push button"
    case "AXMenuItem", "AXMenuBarItem": return "menu item"
    case "AXCheckBox": return "check box"
    case "AXRadioButton": return "radio button"
    case "AXPopUpButton", "AXComboBox": return "combo box"
    case "AXTextField", "AXSearchField": return "entry"
    case "AXTextArea": return "text"
    case "AXStaticText": return "label"
    case "AXImage": return "image"
    case "AXLink": return "link"
    case "AXTable": return "table"
    case "AXRow": return "table row"
    case "AXCell": return "table cell"
    case "AXOutline": return "tree"
    case "AXList": return "list"
    case "AXTabGroup": return "page tab list"
    case "AXToolbar": return "tool bar"
    case "AXMenuBar": return "menu bar"
    case "AXMenu": return "menu"
    case "AXSheet": return "dialog"
    case "AXWebArea": return "document web"
    case "AXHeading": return "heading"
    case "AXParagraph": return "paragraph"
    case "AXSlider": return "slider"
    case "AXIncrementor": return "spin button"
    case "AXProgressIndicator": return "progress bar"
    case "AXSeparator": return "separator"
    case "AXDisclosureTriangle": return "toggle button"
    case "AXScrollArea": return "scroll pane"
    case "AXSplitGroup": return "split pane"
    case "AXGroup": return "panel"
    case "AXWindow": return "window"
    default:
        if raw.hasPrefix("AX") { return String(raw.dropFirst(2)).lowercased() }
        return raw.lowercased()
    }
}

/// Recursively build the Computer Use AX node shape for one element.
func buildAxNode(_ el: AXUIElement, depth: Int, budget: inout Int) -> [String: Any]? {
    if budget <= 0 || depth > 40 { return nil }
    budget -= 1

    let rawRole = axString(el, kAXRoleAttribute as String) ?? "unknown"
    var node: [String: Any] = ["role": normalizeRole(rawRole)]

    if let title = axString(el, kAXTitleAttribute as String), !title.isEmpty { node["name"] = title }
    if let desc = axString(el, kAXDescriptionAttribute as String), !desc.isEmpty, desc != node["name"] as? String {
        node["description"] = desc
    }
    if let raw = axAttr(el, kAXValueAttribute as String) {
        if let s = raw as? String, !s.isEmpty { node["value"] = s }
        else if let n = raw as? NSNumber { node["value"] = n.stringValue }
    }

    var states: [String] = []
    if rawRole == "AXTextField" || rawRole == "AXTextArea" || rawRole == "AXComboBox" { states.append("editable") }
    if axBool(el, kAXEnabledAttribute as String) == true { states.append("enabled") }
    if axBool(el, kAXFocusedAttribute as String) == true { states.append("focused") }
    if axBool(el, kAXSelectedAttribute as String) == true { states.append("selected") }
    if axBool(el, kAXExpandedAttribute as String) == true { states.append("expanded") }
    if !states.isEmpty { node["states"] = states }

    let actions = axActions(el)
    if !actions.isEmpty { node["actions"] = actions }

    let id = "ax:\(axNextId)"
    axNextId += 1
    axElementMap[id] = el
    node["id"] = id

    var children: [[String: Any]] = []
    if let kids = axAttr(el, kAXChildrenAttribute as String) as? [AXUIElement] {
        for child in kids {
            if let k = buildAxNode(child, depth: depth + 1, budget: &budget) { children.append(k) }
        }
    }
    node["children"] = children
    return node
}

/// Find the AX window that best matches a CG window record.
func findAxWindow(pid: pid_t, window: [String: Any]) -> AXUIElement? {
    let app = AXUIElementCreateApplication(pid)
    guard let windows = axAttr(app, kAXWindowsAttribute as String) as? [AXUIElement] else { return nil }
    let wantTitle = (window["title"] as? String) ?? ""
    var wantRect = CGRect(x: num(window, "x") ?? 0, y: num(window, "y") ?? 0, width: num(window, "width") ?? 0, height: num(window, "height") ?? 0)

    var best: AXUIElement?
    var bestScore = Double.greatestFiniteMagnitude
    for w in windows {
        var score = 0.0
        let t = axString(w, kAXTitleAttribute as String) ?? ""
        if !wantTitle.isEmpty && t == wantTitle { score -= 1000 }
        if let p = axPoint(w), let s = axSize(w) {
            let r = CGRect(x: p.x, y: p.y, width: s.width, height: s.height)
            score += abs(r.minX - wantRect.minX) + abs(r.minY - wantRect.minY) + abs(r.width - wantRect.width) + abs(r.height - wantRect.height)
        }
        if score < bestScore {
            bestScore = score
            best = w
        }
    }
    return best
}

func performSecondaryAction(elementId: String, action: String) throws -> Any {
    guard let el = axElementMap[elementId] else {
        throw HelperError("perform_secondary_action: unknown element_id \(elementId); call get_window_state first")
    }
    let err = AXUIElementPerformAction(el, action as CFString)
    if err != .success { throw HelperError("perform_secondary_action: AX action \(action) failed (AXError \(err.rawValue))") }
    return NSNull()
}
