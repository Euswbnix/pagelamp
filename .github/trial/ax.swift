// Reads and presses what an app shows, through macOS's accessibility interface, as a screen reader does.
//   ax trusted                    may this process use it at all? (asks nobody)
//   ax read <pid>                 everything in its windows, as JSON
//   ax press <pid> <label> [role]  the last enabled button or link with exactly this label
//   ax type <pid> <label> <text>  types into the one field whose label begins so
//   ax value <pid> <label>        1 or 0: a tick box or a switch
//   ax windows                    every window on the screen: owner, process, layer, size
//   ax quit <pid>                 as Quit in its menu
import AppKit
import ApplicationServices

func get(_ e: AXUIElement, _ name: String) -> CFTypeRef? {
  var v: CFTypeRef?
  return AXUIElementCopyAttributeValue(e, name as CFString, &v) == .success ? v : nil
}
func text(_ e: AXUIElement, _ name: String) -> String { ((get(e, name) as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
func children(_ e: AXUIElement) -> [AXUIElement] { (get(e, "AXChildren") as? [AXUIElement]) ?? [] }

struct Item { let element: AXUIElement; let role: String; let label: String; let enabled: Bool }
/// The words inside an element, for a link or button without a title of its own.
func words(_ e: AXUIElement, _ depth: Int = 0) -> String {
  if depth > 8 { return "" }
  if text(e, "AXRole") == "AXStaticText" { return text(e, "AXValue") }
  return children(e).map { words($0, depth + 1) }.filter { !$0.isEmpty }.joined(separator: " ")
}
let pressable = ["AXButton", "AXLink", "AXMenuButton", "AXRadioButton", "AXCheckBox", "AXPopUpButton"]
func walk(_ e: AXUIElement, _ depth: Int, _ out: inout [Item]) {
  if depth > 80 || out.count > 5000 { return }
  let role = text(e, "AXRole")
  let own = [text(e, "AXTitle"), text(e, "AXDescription"), text(e, "AXValue")].first { !$0.isEmpty } ?? ""
  let label = own.isEmpty && pressable.contains(role) ? words(e) : own
  if !label.isEmpty || pressable.contains(role) {
    out.append(Item(element: e, role: role, label: label, enabled: (get(e, "AXEnabled") as? Bool) ?? true))
  }
  for c in children(e) { walk(c, depth + 1, &out) }
}
func items(_ pid: pid_t) -> [Item] {
  let app = AXUIElementCreateApplication(pid)
  AXUIElementSetMessagingTimeout(app, 10)
  // The web page builds its tree only when somebody asks for it.
  AXUIElementSetAttributeValue(app, "AXEnhancedUserInterface" as CFString, kCFBooleanTrue)
  var out: [Item] = []
  for w in (get(app, "AXWindows") as? [AXUIElement]) ?? [] { walk(w, 0, &out) }
  return out
}
func say(_ value: Any) { print(String(data: try! JSONSerialization.data(withJSONObject: value, options: [.sortedKeys, .withoutEscapingSlashes]), encoding: .utf8)!) }

let args = CommandLine.arguments
switch args.dropFirst().first {
case "trusted": print(AXIsProcessTrusted())
case "read": say(items(pid_t(args[2])!).map { ["role": $0.role, "label": $0.label, "value": text($0.element, "AXValue"), "enabled": $0.enabled] as [String: Any] })
case "press":
  let all = items(pid_t(args[2])!).filter { pressable.contains($0.role) && $0.label == args[3] && $0.enabled && (args.count < 5 || $0.role == args[4]) }
  // The last one: a dialog's button comes after the page's.
  guard let it = all.last else { print("not there"); exit(4) }
  AXUIElementPerformAction(it.element, "AXScrollToVisible" as CFString)
  let r = AXUIElementPerformAction(it.element, kAXPressAction as CFString)
  print("\(it.role) \(all.count) \(r.rawValue)"); exit(r == .success ? 0 : 5)
case "type":
  let pid = pid_t(args[2])!, fields = items(pid).filter { $0.role == "AXTextField" && $0.label.hasPrefix(args[3]) }
  guard fields.count == 1, let field = fields.first?.element else { print("\(fields.count) fields"); exit(4) }
  NSRunningApplication(processIdentifier: pid)?.activate()
  AXUIElementPerformAction(field, "AXScrollToVisible" as CFString)
  AXUIElementSetAttributeValue(field, kAXFocusedAttribute as CFString, kCFBooleanTrue)
  usleep(400_000)
  guard (get(field, "AXFocused") as? Bool) == true else { print("not focused"); exit(5) }
  // Real key presses: the page hears of them as of a student's.
  for c in args[4] {
    let units = Array(String(c).utf16)
    for down in [true, false] {
      let e = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: down)!
      e.keyboardSetUnicodeString(stringLength: units.count, unicodeString: units); e.post(tap: .cghidEventTap)
    }
    usleep(15_000)
  }
  usleep(400_000)
  let held = (get(field, "AXNumberOfCharacters") as? Int) ?? text(field, "AXValue").count
  print("\(held) of \(args[4].count) characters"); exit(held == args[4].count ? 0 : 6)
case "value":
  // A tick box or a switch: 1 or 0.
  let all = items(pid_t(args[2])!).filter { $0.role == "AXCheckBox" && $0.label == args[3] }
  guard let it = all.last else { print("not there"); exit(4) }
  print((get(it.element, "AXValue") as? NSNumber)?.intValue ?? -1)
case "windows":
  let list = (CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]]) ?? []
  say(list.map { w -> [String: Any] in
    let b = w[kCGWindowBounds as String] as? [String: Any] ?? [:]
    return ["owner": w[kCGWindowOwnerName as String] ?? "", "pid": w[kCGWindowOwnerPID as String] ?? 0, "layer": w[kCGWindowLayer as String] ?? 0,
            "width": b["Width"] ?? 0, "height": b["Height"] ?? 0]
  })
case "minimise":
  let win = (get(AXUIElementCreateApplication(pid_t(args[2])!), "AXWindows") as? [AXUIElement])?.first
  print(win.map { AXUIElementSetAttributeValue($0, "AXMinimized" as CFString, kCFBooleanTrue).rawValue } ?? -1)
case "quit": print(NSRunningApplication(processIdentifier: pid_t(args[2])!)?.terminate() ?? false)
case "tree":
  // Everything of a program's windows (or, with "menu", of its item in the menu bar), with what can be done to it.
  let app = AXUIElementCreateApplication(pid_t(args[2])!); AXUIElementSetMessagingTimeout(app, 10)
  func dump(_ e: AXUIElement, _ depth: Int) {
    if depth > 40 { return }
    var names: CFArray?; AXUIElementCopyActionNames(e, &names)
    let actions = ((names as? [String]) ?? []).map { $0.replacingOccurrences(of: "\n", with: " ") }.filter { $0 != "AXScrollToVisible" }
    let says = ["AXRole", "AXSubrole", "AXTitle", "AXDescription", "AXValue"].map { text(e, $0) }.filter { !$0.isEmpty }
    print(String(repeating: "  ", count: depth) + says.joined(separator: " | ") + (actions.isEmpty ? "" : "  {" + actions.joined(separator: "; ") + "}"))
    for c in children(e) { dump(c, depth + 1) }
  }
  if args.count > 3, args[3] == "menu" { if let bar = get(app, "AXExtrasMenuBar") { dump(bar as! AXUIElement, 0) } else { print("no item in the menu bar") } }
  else { for w in (get(app, "AXWindows") as? [AXUIElement]) ?? children(app) { dump(w, 0) } }
case "close":
  // The red button of its window.
  let app = AXUIElementCreateApplication(pid_t(args[2])!)
  guard let w = ((get(app, "AXWindows") as? [AXUIElement]) ?? []).first, let b = get(w, "AXCloseButton") else { print("no window with a close button"); exit(4) }
  print(AXUIElementPerformAction(b as! AXUIElement, kAXPressAction as CFString).rawValue)
case "menubar":
  // ax menubar <pid> <action>: on its item in the menu bar itself, not on what is in its menu.
  let app = AXUIElementCreateApplication(pid_t(args[2])!)
  guard let bar = get(app, "AXExtrasMenuBar"), let item = children(bar as! AXUIElement).first else { print("no item in the menu bar"); exit(4) }
  print(AXUIElementPerformAction(item, args[3] as CFString).rawValue)
case "do":
  // ax do <pid> <words> <action>: on the innermost element with these words that knows this action.
  let app = AXUIElementCreateApplication(pid_t(args[2])!); AXUIElementSetMessagingTimeout(app, 10)
  var found: (AXUIElement, String)?
  func look(_ e: AXUIElement, _ depth: Int) {
    if depth > 40 { return }
    var names: CFArray?; AXUIElementCopyActionNames(e, &names)
    let own = ["AXTitle", "AXDescription", "AXValue"].map { text(e, $0) }.joined(separator: " ") + " " + words(e)
    if args[3].isEmpty || own.contains(args[3]), let action = ((names as? [String]) ?? []).first(where: { $0 == args[4] || $0.contains("Name:" + args[4]) }) { found = (e, action) }
    for c in children(e) { look(c, depth + 1) }
  }
  let roots = args.count > 5 && args[5] == "menu" ? (get(app, "AXExtrasMenuBar").map { [$0 as! AXUIElement] } ?? []) : ((get(app, "AXWindows") as? [AXUIElement]) ?? children(app))
  for r in roots { look(r, 0) }
  guard let (e, action) = found else { print("not there"); exit(4) }
  let done = AXUIElementPerformAction(e, action as CFString); print("\(action.replacingOccurrences(of: "\n", with: " ")) \(done.rawValue)"); exit(done == .success ? 0 : 5)
default: print("ax trusted | read | press | type | windows | quit"); exit(2)
}
