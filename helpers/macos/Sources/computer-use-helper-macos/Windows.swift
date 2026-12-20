//
//  Windows.swift — window enumeration, apps, screenshots, permissions.
//

import Foundation
import AppKit
import ApplicationServices

struct WindowCacheEntry {
    let pid: pid_t
    let record: [String: Any]
}

var windowCache: [Int: WindowCacheEntry] = [:]

func cgWindowList() -> [[String: Any]] {
    guard let info = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] else {
        return []
    }
    return info
}

func frontmostPid() -> pid_t {
    NSWorkspace.shared.frontmostApplication?.processIdentifier ?? 0
}

func normalizeCgWindow(_ info: [String: Any]) -> [String: Any]? {
    guard let layer = info[kCGWindowLayer as String] as? Int, layer == 0 else { return nil }
    guard let wid = info[kCGWindowNumber as String] as? Int else { return nil }
    guard let pidNum = info[kCGWindowOwnerPID as String] as? NSNumber else { return nil }
    let bounds = (info[kCGWindowBounds as String] as? [String: Any]) ?? [:]
    let x = (bounds["X"] as? NSNumber)?.doubleValue ?? 0
    let y = (bounds["Y"] as? NSNumber)?.doubleValue ?? 0
    let w = (bounds["Width"] as? NSNumber)?.doubleValue ?? 0
    let h = (bounds["Height"] as? NSNumber)?.doubleValue ?? 0
    if w <= 1 || h <= 1 { return nil }
    let owner = (info[kCGWindowOwnerName as String] as? String) ?? ""
    let title = (info[kCGWindowName as String] as? String) ?? ""
    let pid = pidNum.int32Value
    return [
        "id": wid,
        "app": owner,
        "title": title,
        "x": x,
        "y": y,
        "width": w,
        "height": h,
        "focused": pid == frontmostPid(),
        "modal": false,
        "window_type": "normal",
    ]
}

func listWindows() throws -> Any {
    var out: [[String: Any]] = []
    for info in cgWindowList() {
        guard let w = normalizeCgWindow(info), let wid = w["id"] as? Int else { continue }
        if let pidNum = info[kCGWindowOwnerPID as String] as? NSNumber {
            windowCache[wid] = WindowCacheEntry(pid: pidNum.int32Value, record: w)
        }
        out.append(w)
    }
    return out
}

func cachedWindow(_ id: Int) -> WindowCacheEntry? {
    if let e = windowCache[id] { return e }
    // Refresh once: the window may have appeared after the last list_windows.
    _ = try? listWindows()
    return windowCache[id]
}

func listApps() -> Any {
    var apps: [[String: Any]] = []
    var seen = Set<String>()
    let fm = FileManager.default
    let dirs = ["/Applications", "/System/Applications", NSHomeDirectory() + "/Applications"]
    for dir in dirs {
        guard let items = try? fm.contentsOfDirectory(atPath: dir) else { continue }
        for item in items where item.hasSuffix(".app") {
            let full = dir + "/" + item
            var bundleId = full
            if let bundle = Bundle(path: full), let bid = bundle.bundleIdentifier { bundleId = bid }
            let name = String(item.dropLast(4))
            if seen.contains(bundleId) { continue }
            seen.insert(bundleId)
            apps.append(["id": bundleId, "name": name, "windows": []])
        }
    }
    apps.sort { (($0["name"] as? String) ?? "").lowercased() < (($1["name"] as? String) ?? "").lowercased() }
    return apps
}

func launchApp(_ app: String) throws -> Any {
    // Absolute/relative path to a .app bundle
    if app.hasPrefix("/") || app.hasPrefix("~") {
        let path = (app as NSString).expandingTildeInPath
        if FileManager.default.fileExists(atPath: path) {
            NSWorkspace.shared.open(URL(fileURLWithPath: path))
            return NSNull()
        }
    }
    // Try by bundle identifier, then by display name, then `open -a`.
    if let bid = app.contains(".") ? NSRunningApplication.runningApplications(withBundleIdentifier: app).first : nil {
        bid.activate(options: [.activateAllWindows])
        return NSNull()
    }
    let apps = listApps() as? [[String: Any]] ?? []
    if let hit = apps.first(where: { (($0["name"] as? String) ?? "").lowercased() == app.lowercased() || (($0["id"] as? String) ?? "") == app }),
       let id = hit["id"] as? String {
        if id.hasPrefix("/") {
            NSWorkspace.shared.open(URL(fileURLWithPath: id))
            return NSNull()
        }
        if let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: id) {
            NSWorkspace.shared.open(url)
            return NSNull()
        }
    }
    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: "/usr/bin/open")
    proc.arguments = ["-a", app]
    try proc.run()
    proc.waitUntilExit()
    if proc.terminationStatus != 0 { throw HelperError("launch_app: could not launch \(app)") }
    return NSNull()
}

func activateWindow(_ wid: Int) throws -> Any {
    guard let entry = cachedWindow(wid) else { throw HelperError("activate_window: unknown window id \(wid)") }
    if let app = NSRunningApplication(processIdentifier: entry.pid) {
        app.activate(options: [.activateAllWindows])
    }
    if let axWin = findAxWindow(pid: entry.pid, window: entry.record) {
        AXUIElementPerformAction(axWin, kAXRaiseAction as CFString)
        AXUIElementSetAttributeValue(axWin, kAXMainAttribute as CFString, kCFBooleanTrue)
    }
    return NSNull()
}

// MARK: - screenshots

var screenshotCounter = 0

func saveJpeg(_ image: CGImage, quality: Double = 0.8) throws -> String {
    let rep = NSBitmapImageRep(cgImage: image)
    guard let data = rep.representation(using: .jpeg, properties: [.compressionFactor: quality]) else {
        throw HelperError("screenshot: JPEG encode failed")
    }
    let dir = NSTemporaryDirectory()
    screenshotCounter += 1
    let path = dir + "computer-use-\(getpid())-\(screenshotCounter).jpg"
    try data.write(to: URL(fileURLWithPath: path))
    return path
}

func captureWindow(_ wid: Int) throws -> CGImage {
    guard let img = CGWindowListCreateImage(.null, .optionIncludingWindow, CGWindowID(wid), [.boundsIgnoreFraming]) else {
        throw HelperError("screenshot: CGWindowListCreateImage failed (window \(wid); check Screen Recording permission)")
    }
    return img
}

func captureScreen() throws -> CGImage {
    if let img = CGWindowListCreateImage(.infinite, .optionOnScreenOnly, kCGNullWindowID, [.boundsIgnoreFraming]) {
        return img
    }
    if let img = CGDisplayCreateImage(CGMainDisplayID()) { return img }
    throw HelperError("screenshot: capture failed (check Screen Recording permission)")
}

func getScreenshot(_ input: [String: Any]) throws -> Any {
    var paths: [String] = []
    if let win = inputWindow(input), let wid = intVal(win, "id") {
        paths.append(try saveJpeg(try captureWindow(wid)))
    } else {
        paths.append(try saveJpeg(try captureScreen()))
    }
    return paths.map { ["filepath": $0] }
}

// MARK: - get_window_state

func getWindowState(_ input: [String: Any]) throws -> Any {
    guard let win = inputWindow(input), let wid = intVal(win, "id") else {
        throw HelperError("get_window_state: window is required")
    }
    let entry = cachedWindow(wid)
    let includeShot = (input["include_screenshot"] as? Bool) ?? true
    var shots: [[String: String]] = []
    if includeShot, let img = try? captureWindow(wid) {
        if let path = try? saveJpeg(img) { shots.append(["filepath": path]) }
    }

    axElementMap.removeAll()
    axNextId = 1

    var tree: [String: Any]
    if let pid = entry?.pid, let axWin = findAxWindow(pid: pid, window: entry!.record) {
        var budget = 4000
        tree = buildAxNode(axWin, depth: 0, budget: &budget) ?? ["role": "unknown", "children": [] as [Any]]
    } else {
        tree = ["role": "window", "name": win["title"] ?? "", "children": [] as [Any]]
    }

    return [
        "window": entry?.record ?? win,
        "ax_tree": tree,
        "ax_tree_source": "ax",
        "screenshots": shots,
    ]
}

// MARK: - permissions

func permissionsReport() -> [String: Any] {
    let accessibility = AXIsProcessTrusted()
    let screen = CGPreflightScreenCaptureAccess()
    return ["accessibility": accessibility, "screen_recording": screen]
}
