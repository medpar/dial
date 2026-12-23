// Clicks at a place on the screen:  tap x y [right|move]
import CoreGraphics
import Foundation
let a = CommandLine.arguments
let p = CGPoint(x: Double(a[1])!, y: Double(a[2])!)
let right = a.count > 3 && a[3] == "right"
func post(_ t: CGEventType) {
    CGEvent(mouseEventSource: nil, mouseType: t, mouseCursorPosition: p, mouseButton: right ? .right : .left)?.post(tap: .cghidEventTap)
    usleep(80_000)
}
post(.mouseMoved)
if !(a.count > 3 && a[3] == "move") {
    post(right ? .rightMouseDown : .leftMouseDown)
    post(right ? .rightMouseUp : .leftMouseUp)
}
