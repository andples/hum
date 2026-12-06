import Carbon.HIToolbox

/// A hotkey as the daemon's `keys` method returns it: lowercase `mods+key`, mods in the
/// order cmd, ctrl, alt, shift (docs/PROTOCOL.md, Hotkeys).
public struct KeySpec: Equatable, Sendable {
    public struct Mods: OptionSet, Sendable, Hashable {
        public let rawValue: Int
        public init(rawValue: Int) { self.rawValue = rawValue }
        public static let cmd = Mods(rawValue: 1)
        public static let ctrl = Mods(rawValue: 2)
        public static let alt = Mods(rawValue: 4)
        public static let shift = Mods(rawValue: 8)

        /// Carbon modifier flags for RegisterEventHotKey.
        public var carbon: UInt32 {
            var m = 0
            if contains(.cmd) { m |= cmdKey }
            if contains(.ctrl) { m |= controlKey }
            if contains(.alt) { m |= optionKey }
            if contains(.shift) { m |= shiftKey }
            return UInt32(m)
        }
    }

    public let mods: Mods
    public let key: String

    public init?(_ spec: String) {
        let parts = spec.lowercased().split(separator: "+", omittingEmptySubsequences: false)
            .map { $0.trimmingCharacters(in: .whitespaces) }
        guard let key = parts.last, !key.isEmpty, parts.allSatisfy({ !$0.isEmpty }) else { return nil }
        var mods: Mods = []
        for m in parts.dropLast() {
            switch m {
            case "cmd", "command", "super", "win", "meta": mods.insert(.cmd)
            case "ctrl", "control": mods.insert(.ctrl)
            case "alt", "opt", "option": mods.insert(.alt)
            case "shift": mods.insert(.shift)
            default: return nil
            }
        }
        self.mods = mods
        self.key = key
    }

    /// ⌃⌥⌘⇧ glyphs in Apple's order, then the key.
    public var display: String {
        var s = ""
        if mods.contains(.ctrl) { s += "⌃" }
        if mods.contains(.alt) { s += "⌥" }
        if mods.contains(.shift) { s += "⇧" }
        if mods.contains(.cmd) { s += "⌘" }
        let glyphs = ["left": "←", "right": "→", "up": "↑", "down": "↓", "return": "↩", "enter": "↩",
                      "escape": "⎋", "esc": "⎋", "tab": "⇥", "space": "Space", "delete": "⌫", "backspace": "⌫"]
        return s + (glyphs[key] ?? key.uppercased())
    }

    /// Keys that sit in the same place on every layout. Letters, digits and punctuation are
    /// looked up in the active layout instead, so a shortcut follows Colemak or Dvorak.
    public static let fixedKeyCodes: [String: Int] = {
        var m: [String: Int] = [
            "space": kVK_Space, "return": kVK_Return, "enter": kVK_Return, "tab": kVK_Tab,
            "escape": kVK_Escape, "esc": kVK_Escape, "delete": kVK_Delete, "backspace": kVK_Delete,
            "forwarddelete": kVK_ForwardDelete, "left": kVK_LeftArrow, "right": kVK_RightArrow,
            "up": kVK_UpArrow, "down": kVK_DownArrow, "home": kVK_Home, "end": kVK_End,
            "pageup": kVK_PageUp, "pagedown": kVK_PageDown,
        ]
        let f = [kVK_F1, kVK_F2, kVK_F3, kVK_F4, kVK_F5, kVK_F6, kVK_F7, kVK_F8, kVK_F9, kVK_F10,
                 kVK_F11, kVK_F12, kVK_F13, kVK_F14, kVK_F15, kVK_F16, kVK_F17, kVK_F18, kVK_F19, kVK_F20]
        for (i, code) in f.enumerated() { m["f\(i + 1)"] = code }
        return m
    }()

    /// The single character a layout-dependent key name stands for, if any.
    public var character: Character? {
        let named = ["minus": "-", "equal": "=", "comma": ",", "period": ".", "slash": "/",
                     "semicolon": ";", "quote": "'", "backslash": "\\", "grave": "`",
                     "leftbracket": "[", "rightbracket": "]"]
        if let c = named[key] { return Character(c) }
        return key.count == 1 ? key.first : nil
    }
}
