import AppKit
import Carbon.HIToolbox
import HumKit

/// Global hotkeys through Carbon's RegisterEventHotKey (no Accessibility permission).
/// Letters and punctuation follow the active keyboard layout.
@MainActor
final class Hotkeys {
    struct Binding {
        let spec: String
        let command: String
    }

    /// Key down / key up for a binding.
    var onPress: ((Binding) -> Void)?
    var onRelease: ((Binding) -> Void)?

    private var refs: [EventHotKeyRef] = []
    private var bindings: [UInt32: Binding] = [:]
    private static var handlerInstalled = false
    nonisolated(unsafe) static weak var current: Hotkeys?

    init() {
        Hotkeys.current = self
        Self.installHandler()
    }

    /// Replaces every binding. Returns the specs that couldn't be registered.
    @discardableResult
    func set(_ specs: [String: String]) -> [String] {
        for r in refs { UnregisterEventHotKey(r) }
        refs.removeAll()
        bindings.removeAll()
        var failed: [String] = []
        var id: UInt32 = 1
        for (spec, command) in specs.sorted(by: { $0.key < $1.key }) {
            guard let k = KeySpec(spec), let code = Self.keyCode(k) else { failed.append(spec); continue }
            var ref: EventHotKeyRef?
            let hid = EventHotKeyID(signature: OSType(0x48554D21), id: id) // "HUM!"
            if RegisterEventHotKey(UInt32(code), k.mods.carbon, hid, GetApplicationEventTarget(), 0, &ref) == noErr,
               let ref {
                refs.append(ref)
                bindings[id] = Binding(spec: spec, command: command)
                id += 1
            } else {
                failed.append(spec)
            }
        }
        debugLog("hotkeys registered \(bindings.count), failed \(failed)")
        return failed
    }

    private func fire(_ id: UInt32, pressed: Bool) {
        guard let b = bindings[id] else { return }
        debugLog("hotkey \(b.spec) \(pressed ? "down" : "up") -> \(b.command)")
        if pressed { onPress?(b) } else { onRelease?(b) }
    }

    private static func installHandler() {
        guard !handlerInstalled else { return }
        handlerInstalled = true
        var specs = [
            EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed)),
            EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyReleased)),
        ]
        InstallEventHandler(GetApplicationEventTarget(), { _, event, _ in
            guard let event else { return noErr }
            var hid = EventHotKeyID()
            GetEventParameter(event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID), nil,
                              MemoryLayout<EventHotKeyID>.size, nil, &hid)
            let pressed = GetEventKind(event) == UInt32(kEventHotKeyPressed)
            let id = hid.id
            // Hand off through the main queue rather than asserting isolation here: Carbon can
            // deliver this while a permission prompt is up, and the executor check in
            // `MainActor.assumeIsolated` crashed there (2026-12-07, holding the voice key).
            DispatchQueue.main.async { Hotkeys.current?.fire(id, pressed: pressed) }
            return noErr
        }, 2, &specs, nil, nil)
    }

    static func keyCode(_ k: KeySpec) -> Int? {
        if let code = KeySpec.fixedKeyCodes[k.key] { return code }
        guard let ch = k.character else { return nil }
        return layoutKeyCode(for: ch)
    }

    /// The key that types `char` in the active layout.
    static func layoutKeyCode(for char: Character) -> Int? {
        guard let source = TISCopyCurrentKeyboardLayoutInputSource()?.takeRetainedValue(),
              let raw = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) else { return nil }
        let data = Unmanaged<CFData>.fromOpaque(raw).takeUnretainedValue() as Data
        return data.withUnsafeBytes { buf -> Int? in
            guard let layout = buf.bindMemory(to: UCKeyboardLayout.self).baseAddress else { return nil }
            for code in 0..<UInt16(128) {
                var dead: UInt32 = 0, length = 0
                var chars = [UniChar](repeating: 0, count: 4)
                guard UCKeyTranslate(layout, code, UInt16(kUCKeyActionDisplay), 0, UInt32(LMGetKbdType()),
                                     OptionBits(1 << kUCKeyTranslateNoDeadKeysBit), &dead, 4, &length, &chars) == noErr,
                      length == 1, let scalar = UnicodeScalar(chars[0]),
                      Character(scalar).lowercased() == String(char).lowercased() else { continue }
                return Int(code)
            }
            return nil
        }
    }
}
