#requires -Version 5.1

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName System.Core

Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class ComputerUseNative {
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint dwFlags, uint dx, uint dy, int dwData, UIntPtr dwExtraInfo);
    [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
    [DllImport("user32.dll")] public static extern short VkKeyScan(char ch);
    [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint uCode, uint uMapType);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    public struct RECT { public int Left, Top, Right, Bottom; }
}
"@

$script:axMap = @{}
$script:axNextId = 1
$script:shotCounter = 0

# UIA ControlType (lowercased) -> the cross-platform role vocabulary the daemon's
# reader understands (AT-SPI-style lowercase names, as the macOS helper emits).
$script:roleMap = @{
    "hyperlink" = "link"; "tabitem" = "tab"; "combobox" = "combo box"; "edit" = "entry"
    "treeitem" = "tree item"; "radiobutton" = "radio button"; "checkbox" = "check box"
    "menuitem" = "menu item"; "listitem" = "list item"; "button" = "push button"
    "headeritem" = "column header"; "header" = "column header"; "spinner" = "spin button"
    "progressbar" = "progress bar"; "toolbar" = "tool bar"; "menubar" = "menu bar"
    "scrollbar" = "scroll bar"
}

function Get-Field($obj, [string]$name) {
    if ($null -eq $obj) { return $null }
    $p = $obj.PSObject.Properties[$name]
    if ($null -ne $p) { return $p.Value }
    return $null
}

function To-Int($v, [int]$default = 0) {
    if ($null -eq $v) { return $default }
    try { return [int]$v } catch { return $default }
}

function To-Double($v, [double]$default = 0.0) {
    if ($null -eq $v) { return $default }
    try { return [double]$v } catch { return $default }
}

function Get-WindowRecord($proc) {
    $rect = New-Object ComputerUseNative+RECT
    [void][ComputerUseNative]::GetWindowRect($proc.MainWindowHandle, [ref]$rect)
    return [ordered]@{
        id          = [int64]$proc.MainWindowHandle.ToInt64()
        app         = $proc.ProcessName
        title       = if ($null -eq $proc.MainWindowTitle) { "" } else { [string]$proc.MainWindowTitle }
        x           = $rect.Left
        y           = $rect.Top
        width       = [Math]::Max(0, $rect.Right - $rect.Left)
        height      = [Math]::Max(0, $rect.Bottom - $rect.Top)
        focused     = ($proc.MainWindowHandle -eq [ComputerUseNative]::GetForegroundWindow())
        modal       = $false
        window_type = "normal"
    }
}

function List-Windows {
    $out = @()
    $fg = [ComputerUseNative]::GetForegroundWindow()
    foreach ($p in (Get-Process | Where-Object { $_.MainWindowHandle -ne [IntPtr]::Zero })) {
        try { $out += (Get-WindowRecord $p) } catch { }
    }
    return ,$out
}

function Find-Window($inp) {
    $win = Get-Field $inp "window"
    if ($null -eq $win) { throw "window is required" }
    $wid = To-Int (Get-Field $win "id")
    $rec = $null
    foreach ($w in (List-Windows)) { if ([int64]$w.id -eq [int64]$wid) { $rec = $w; break } }
    if ($null -eq $rec) { $rec = $win }
    return @{ handle = [IntPtr][int64]$wid; record = $rec }
}

function Get-UiaNode($el, [int]$depth, [ref]$budget) {
    if ($budget.Value -le 0 -or $depth -gt 40) { return $null }
    $budget.Value = $budget.Value - 1
    try {
        $cur = $el.Current
        $role = $cur.ControlType.ProgrammaticName -replace '^ControlType\.', ''
        $role = $role.ToLower()
        if ($script:roleMap.ContainsKey($role)) { $role = $script:roleMap[$role] }
        $node = [ordered]@{
            role     = $role
            children = @()
        }
        if ($cur.Name) { $node.name = [string]$cur.Name }
        $states = @()
        if ($cur.IsEnabled) { $states += "enabled" }
        if ($cur.HasKeyboardFocus) { $states += "focused" }
        $actions = @()
        $value = $null
        try {
            $vp = $null
            if ($el.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$vp)) {
                $value = $vp.Current.Value
                $states += "editable"
                $actions += "setValue"
            }
        } catch { }
        try {
            $ip = $null
            if ($el.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$ip)) { $actions += "click" }
        } catch { }
        try {
            $tp = $null
            if ($el.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$tp)) { $actions += "toggle" }
        } catch { }
        if ($null -ne $value -and "$value" -ne "") { $node.value = [string]$value }
        if ($states.Count -gt 0) { $node.states = $states }
        if ($actions.Count -gt 0) { $node.actions = $actions }
        $id = "ax:$($script:axNextId)"
        $script:axNextId++
        $script:axMap[$id] = $el
        $node.id = $id

        $walker = [System.Windows.Automation.TreeWalker]::ControlViewWalker
        $child = $walker.GetFirstChild($el)
        $kids = @()
        while ($null -ne $child -and $budget.Value -gt 0) {
            $k = Get-UiaNode $child ($depth + 1) $budget
            if ($null -ne $k) { $kids += $k }
            $child = $walker.GetNextSibling($child)
        }
        $node.children = $kids
        return $node
    } catch {
        return $null
    }
}

function Get-WindowState($inp) {
    $w = Find-Window $inp
    $includeShot = Get-Field $inp "include_screenshot"
    $script:axMap = @{}
    $script:axNextId = 1

    $tree = [ordered]@{ role = "window"; children = @() }
    try {
        $root = [System.Windows.Automation.AutomationElement]::FromHandle($w.handle)
        if ($null -ne $root) {
            $budget = 2000
            $b = [ref]$budget
            $built = Get-UiaNode $root 0 $b
            if ($null -ne $built) { $tree = $built }
        }
    } catch {
    }

    $shots = @()
    if ($includeShot -ne $false) {
        try {
            $r = $w.record
            $path = Save-Screenshot -x ([int]$r.x) -y ([int]$r.y) -w ([int]$r.width) -h ([int]$r.height)
            $shots += [ordered]@{ filepath = $path }
        } catch { }
    }

    return [ordered]@{
        window         = $w.record
        ax_tree        = $tree
        ax_tree_source = "uia"
        screenshots    = $shots
    }
}

function Save-Screenshot([int]$x, [int]$y, [int]$w, [int]$h) {
    if ($w -le 0 -or $h -le 0) {
        $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        $x = 0; $y = 0; $w = $bounds.Width; $h = $bounds.Height
    }
    $bmp = New-Object System.Drawing.Bitmap $w, $h
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($x, $y, 0, 0, (New-Object System.Drawing.Size $w, $h))
    $g.Dispose()
    $script:shotCounter++
    $path = Join-Path $env:TEMP ("computer-use-{0}-{1}.jpg" -f $PID, $script:shotCounter)
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Jpeg)
    $bmp.Dispose()
    return $path
}

function Get-Screenshot($inp) {
    $win = Get-Field $inp "window"
    if ($null -ne $win) {
        $rec = (Find-Window $inp).record
        return @([ordered]@{ filepath = (Save-Screenshot -x ([int]$rec.x) -y ([int]$rec.y) -w ([int]$rec.width) -h ([int]$rec.height)) })
    }
    return @([ordered]@{ filepath = (Save-Screenshot -x 0 -y 0 -w 0 -h 0) })
}

function List-Apps {
    $apps = @()
    $seen = @{}
    $dirs = @(
        (Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs"),
        (Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs")
    )
    $shell = New-Object -ComObject WScript.Shell
    foreach ($d in $dirs) {
        if (-not (Test-Path $d)) { continue }
        foreach ($lnk in (Get-ChildItem -Path $d -Recurse -Filter *.lnk -ErrorAction SilentlyContinue)) {
            try {
                $sc = $shell.CreateShortcut($lnk.FullName)
                $target = $sc.TargetPath
                if (-not $target) { continue }
                if ($seen.ContainsKey($target)) { continue }
                $seen[$target] = $true
                $apps += [ordered]@{ id = $target; name = $lnk.BaseName; windows = @() }
            } catch { }
        }
    }
    return ,$apps
}

function Launch-App($inp) {
    $app = Get-Field $inp "app"
    if (-not $app) { throw "launch_app: app is required" }
    Start-Process -FilePath $app
    return $null
}

function Activate-Window($inp) {
    $w = Find-Window $inp
    [void][ComputerUseNative]::ShowWindow($w.handle, 9)
    [void][ComputerUseNative]::SetForegroundWindow($w.handle)
    return $null
}

function Get-Point($inp) {
    $elId = Get-Field $inp "element_id"
    if ($elId) {
        if (-not $script:axMap.ContainsKey($elId)) { throw "element_id $elId not found; call get_window_state first" }
        $el = $script:axMap[$elId]
        $r = $el.Current.BoundingRectangle
        return @{ x = [int]($r.X + $r.Width / 2); y = [int]($r.Y + $r.Height / 2) }
    }
    $x = Get-Field $inp "x"
    $y = Get-Field $inp "y"
    if ($null -eq $x -or $null -eq $y) {
        $p = [System.Windows.Forms.Cursor]::Position
        return @{ x = $p.X; y = $p.Y }
    }
    $px = To-Int $x
    $py = To-Int $y
    $win = Get-Field $inp "window"
    if ($null -ne $win) {
        $px += (To-Int (Get-Field $win "x"))
        $py += (To-Int (Get-Field $win "y"))
    }
    return @{ x = $px; y = $py }
}

function Invoke-Click($inp) {
    $elId = Get-Field $inp "element_id"
    $button = [string](Get-Field $inp "mouse_button")
    $count = To-Int (Get-Field $inp "click_count") 1
    if (-not $button) { $button = "left" }
    $duration = To-Double (Get-Field $inp "duration") 0
    $p = Get-Point $inp
    [void][ComputerUseNative]::SetCursorPos($p.x, $p.y)
    $down = 0x0002; $up = 0x0004
    if ($button -in @("right", "r")) { $down = 0x0008; $up = 0x0010 }
    elseif ($button -in @("middle", "m")) { $down = 0x0020; $up = 0x0040 }
    for ($i = 0; $i -lt [Math]::Max(1, $count); $i++) {
        [ComputerUseNative]::mouse_event($down, 0, 0, 0, [UIntPtr]::Zero)
        if ($duration -gt 0) { Start-Sleep -Milliseconds ([Math]::Min(5000, $duration)) }
        [ComputerUseNative]::mouse_event($up, 0, 0, 0, [UIntPtr]::Zero)
        Start-Sleep -Milliseconds 25
    }
    return $null
}

function Invoke-Move($inp) {
    $p = Get-Point $inp
    [void][ComputerUseNative]::SetCursorPos($p.x, $p.y)
    return $null
}

function Invoke-MoveRelative($inp) {
    $dx = To-Int (Get-Field $inp "dx") 0
    $dy = To-Int (Get-Field $inp "dy") 0
    $p = [System.Windows.Forms.Cursor]::Position
    [void][ComputerUseNative]::SetCursorPos($p.X + $dx, $p.Y + $dy)
    return $null
}

function Invoke-Drag($inp) {
    $path = Get-Field $inp "path"
    if ($null -eq $path -or $path.Count -lt 2) { throw "drag: path with at least two points is required" }
    $win = Get-Field $inp "window"
    $ox = 0; $oy = 0
    if ($null -ne $win) { $ox = To-Int (Get-Field $win "x"); $oy = To-Int (Get-Field $win "y") }
    $first = $path[0]
    [void][ComputerUseNative]::SetCursorPos((To-Int (Get-Field $first "x")) + $ox, (To-Int (Get-Field $first "y")) + $oy)
    Start-Sleep -Milliseconds 40
    [ComputerUseNative]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
    for ($i = 1; $i -lt $path.Count; $i++) {
        $pt = $path[$i]
        [void][ComputerUseNative]::SetCursorPos((To-Int (Get-Field $pt "x")) + $ox, (To-Int (Get-Field $pt "y")) + $oy)
        Start-Sleep -Milliseconds 15
    }
    [ComputerUseNative]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
    return $null
}

function Invoke-Scroll($inp) {
    $dir = [string](Get-Field $inp "direction")
    $pixels = To-Int (Get-Field $inp "pixels") 240
    $x = Get-Field $inp "x"; $y = Get-Field $inp "y"; $elId = Get-Field $inp "element_id"
    if (($null -ne $x -and $null -ne $y) -or $elId) {
        # Get-Point adds the window origin for window-relative x/y and resolves element centres.
        $p = Get-Point $inp
        [void][ComputerUseNative]::SetCursorPos($p.x, $p.y)
    }
    $delta = 0
    $flag = 0x0800   # MOUSEEVENTF_WHEEL (vertical)
    switch ($dir.ToLower()) {
        "down"  { $delta = -1 * $pixels }
        "d"     { $delta = -1 * $pixels }
        "up"    { $delta = $pixels }
        "u"     { $delta = $pixels }
        "right" { $delta = $pixels; $flag = 0x1000 }    # MOUSEEVENTF_HWHEEL (horizontal)
        "r"     { $delta = $pixels; $flag = 0x1000 }
        "left"  { $delta = -1 * $pixels; $flag = 0x1000 }
        "l"     { $delta = -1 * $pixels; $flag = 0x1000 }
        default { throw "scroll: direction must be up|down|left|right" }
    }
    [ComputerUseNative]::mouse_event($flag, 0, 0, $delta, [UIntPtr]::Zero)
    return $null
}

$script:vkMap = @{
    "return" = 0x0D; "enter" = 0x0D; "tab" = 0x09; "space" = 0x20; "escape" = 0x1B; "esc" = 0x1B
    "backspace" = 0x08; "delete" = 0x2E; "insert" = 0x2D
    "up" = 0x26; "down" = 0x28; "left" = 0x25; "right" = 0x27
    "home" = 0x24; "end" = 0x23; "pageup" = 0x21; "pagedown" = 0x22
    "f1" = 0x70; "f2" = 0x71; "f3" = 0x72; "f4" = 0x73; "f5" = 0x74; "f6" = 0x75
    "f7" = 0x76; "f8" = 0x77; "f9" = 0x78; "f10" = 0x79; "f11" = 0x7A; "f12" = 0x7B
}

function Get-Chord($chord) {
    # Keep the key's case: "A" and "?" need Shift (VkKeyScan reports it), so only the
    # modifier / named-key lookups are case-insensitive.
    $parts = @($chord.Split("+") | ForEach-Object { $_.Trim() } | Where-Object { $_ -ne "" })
    $mods = @()
    $key = $null
    for ($i = 0; $i -lt $parts.Count; $i++) {
        $p = $parts[$i]
        $isLast = ($i -eq $parts.Count - 1)
        switch ($p.ToLower()) {
            "ctrl"    { $mods += 0x11 }
            "control" { $mods += 0x11 }
            "shift"   { $mods += 0x10 }
            "alt"     { $mods += 0x12 }
            "option"  { $mods += 0x12 }
            "win"     { $mods += 0x5B }
            "super"   { $mods += 0x5B }
            "cmd"     { $mods += 0x5B }
            default   { if ($isLast) { $key = $p } else { throw "press_key: unknown modifier $p" } }
        }
    }
    if (-not $key) { throw "press_key: no key in chord" }
    $vk = $null
    if ($script:vkMap.ContainsKey($key.ToLower())) { $vk = $script:vkMap[$key.ToLower()] }
    elseif ($key.Length -eq 1) {
        $scan = [ComputerUseNative]::VkKeyScan($key[0])
        if ($scan -ne -1) {
            $vk = $scan -band 0xFF
            # VkKeyScan returns the modifier state the character needs in the high byte
            # (1 = Shift, 2 = Ctrl, 4 = Alt). Without this, "A" typed "a" and "?" typed "/".
            if (($scan -band 0x0100) -and ($mods -notcontains 0x10)) { $mods += 0x10 }
            if (($scan -band 0x0200) -and ($mods -notcontains 0x11)) { $mods += 0x11 }
            if (($scan -band 0x0400) -and ($mods -notcontains 0x12)) { $mods += 0x12 }
        }
    }
    if ($null -eq $vk) { throw "press_key: unsupported key '$key'" }
    return @{ mods = $mods; vk = [byte]$vk }
}

function Send-Key([byte]$vk, [bool]$down) {
    $flags = if ($down) { 0 } else { 2 }
    $scan = [byte]([ComputerUseNative]::MapVirtualKey($vk, 0) -band 0xFF)
    [ComputerUseNative]::keybd_event($vk, $scan, $flags, [UIntPtr]::Zero)
}

function Invoke-PressKey($inp, [bool]$isDown = $false, [bool]$isUp = $false) {
    $chord = [string](Get-Field $inp "key")
    if (-not $chord) { throw "press_key: key is required" }
    $c = Get-Chord $chord
    if ($isUp) {
        Send-Key $c.vk $false
        for ($i = $c.mods.Count - 1; $i -ge 0; $i--) { Send-Key ([byte]$c.mods[$i]) $false }
        return $null
    }
    foreach ($m in $c.mods) { Send-Key ([byte]$m) $true }
    Send-Key $c.vk $true
    if (-not $isDown) {
        $dur = To-Double (Get-Field $inp "duration") 0
        if ($dur -gt 0) { Start-Sleep -Milliseconds ([Math]::Min(5000, $dur)) }
        Send-Key $c.vk $false
        for ($i = $c.mods.Count - 1; $i -ge 0; $i--) { Send-Key ([byte]$c.mods[$i]) $false }
    }
    return $null
}

function Invoke-TypeText($inp) {
    $text = [string](Get-Field $inp "text")
    $elId = Get-Field $inp "element_id"
    if ($elId -and $script:axMap.ContainsKey($elId)) {
        try {
            $el = $script:axMap[$elId]
            $vp = $null
            if ($el.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$vp)) {
                $vp.SetValue($text)
                return $null
            }
        } catch { }
    }
    $old = $null
    try { $old = Get-Clipboard -Raw -ErrorAction SilentlyContinue } catch { }
    Set-Clip $text
    Send-Key 0x11 $true; Send-Key 0x56 $true; Send-Key 0x56 $false; Send-Key 0x11 $false
    Start-Sleep -Milliseconds 250
    Set-Clip ([string]$old)
    return $null
}

function Set-Clip([string]$s) {
    try {
        if ([string]::IsNullOrEmpty($s)) { [System.Windows.Forms.Clipboard]::Clear() }
        else { [System.Windows.Forms.Clipboard]::SetText($s) }
    } catch { [Console]::Error.WriteLine("set-clip failed: " + $_.Exception.Message) }
}

function Invoke-ClipboardRead {
    try { $t = Get-Clipboard -Raw -ErrorAction SilentlyContinue } catch { $t = $null }
    if ($null -eq $t) { return "" }
    return [string]$t
}

function Invoke-ClipboardWrite($inp) {
    $handle = [string](Get-Field $inp "handle")
    Set-Clip $handle
    Send-Key 0x11 $true; Send-Key 0x56 $true; Send-Key 0x56 $false; Send-Key 0x11 $false
    return $null
}

function Invoke-SecondaryAction($inp) {
    $elId = [string](Get-Field $inp "element_id")
    $action = ([string](Get-Field $inp "action")).ToLower()
    if (-not $script:axMap.ContainsKey($elId)) { throw "perform_secondary_action: unknown element_id $elId" }
    $el = $script:axMap[$elId]
    if ($action -in @("click", "invoke", "press")) {
        $ip = $null
        if ($el.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$ip)) { $ip.Invoke(); return $null }
        throw "perform_secondary_action: element has no Invoke pattern"
    }
    if ($action -in @("toggle", "check", "uncheck")) {
        $tp = $null
        if ($el.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$tp)) { $tp.Toggle(); return $null }
        throw "perform_secondary_action: element has no Toggle pattern"
    }
    if ($action -eq "setvalue") {
        $vp = $null
        if ($el.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$vp)) { $vp.SetValue([string](Get-Field $inp "text")); return $null }
        throw "perform_secondary_action: element has no Value pattern"
    }
    throw "perform_secondary_action: unsupported action '$action'"
}

function Dispatch($msg) {
    $id = To-Int (Get-Field $msg "id")
    $command = [string](Get-Field $msg "command")
    $inp = Get-Field $msg "input"
    try {
        $out = switch ($command) {
            "list_windows"           { List-Windows }
            "get_window_state"       { Get-WindowState $inp }
            "get_screenshot"         { Get-Screenshot $inp }
            "list_apps"              { List-Apps }
            "launch_app"             { Launch-App $inp }
            "activate_window"        { Activate-Window $inp }
            "click"                  { Invoke-Click $inp }
            "move"                   { Invoke-Move $inp }
            "move_relative"          { Invoke-MoveRelative $inp }
            "drag"                   { Invoke-Drag $inp }
            "scroll"                 { Invoke-Scroll $inp }
            "press_key"              { Invoke-PressKey $inp }
            "key_down"               { Invoke-PressKey $inp $true $false }
            "key_up"                 { Invoke-PressKey $inp $false $true }
            "type_text"              { Invoke-TypeText $inp }
            "type_characters"        { Invoke-TypeText $inp }
            "clipboard_read"         { Invoke-ClipboardRead }
            "clipboard_write"        { Invoke-ClipboardWrite $inp }
            "clipboard_release"      { $null }
            "perform_secondary_action" { Invoke-SecondaryAction $inp }
            default                  { throw "unknown command: $command" }
        }
        $resp = [ordered]@{ id = $id; ok = $true; output = $out; error = $null }
        return ($resp | ConvertTo-Json -Depth 64 -Compress)
    } catch {
        $resp = [ordered]@{ id = $id; ok = $false; output = $null; error = $_.Exception.Message }
        return ($resp | ConvertTo-Json -Depth 6 -Compress)
    }
}

[Console]::Error.WriteLine("computer-use-helper (Windows) ready")
$stdin = [Console]::In
while ($null -ne ($line = $stdin.ReadLine())) {
    $t = $line.Trim()
    if (-not $t) { continue }
    try {
        $msg = $t | ConvertFrom-Json
        [Console]::Out.WriteLine((Dispatch $msg))
    } catch {
        $err = [ordered]@{ id = 0; ok = $false; output = $null; error = "invalid request: $($_.Exception.Message)" }
        [Console]::Out.WriteLine(($err | ConvertTo-Json -Compress))
    }
    [Console]::Out.Flush()
}
