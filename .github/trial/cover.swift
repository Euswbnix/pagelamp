// An opaque window over the whole screen, above every other app's: what is behind it can't be seen.
import AppKit
let app = NSApplication.shared; app.setActivationPolicy(.regular)
let window = NSWindow(contentRect: NSScreen.main!.frame, styleMask: [.borderless], backing: .buffered, defer: false)
window.backgroundColor = .darkGray; window.isOpaque = true; window.level = .floating; window.makeKeyAndOrderFront(nil); app.activate(ignoringOtherApps: true); app.run()
