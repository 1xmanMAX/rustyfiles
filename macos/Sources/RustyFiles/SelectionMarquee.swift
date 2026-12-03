import AppKit

/// Tracks a background drag in document coordinates, independent of AppKit's deferred selection.
@MainActor
final class SelectionMarquee: NSView {
    private var box: NSRect = .zero

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func draw(_ dirtyRect: NSRect) {
        NSColor.controlAccentColor.withAlphaComponent(0.15).setFill()
        box.fill()
        NSColor.controlAccentColor.withAlphaComponent(0.8).setStroke()
        NSBezierPath(rect: box.insetBy(dx: 0.5, dy: 0.5)).stroke()
    }

    /// Returns false for a plain click, so the caller can preserve native click handling.
    static func track(from event: NSEvent, in view: NSView, update: (NSRect) -> Void) -> Bool {
        guard let window = view.window else { return false }
        let origin = view.convert(event.locationInWindow, from: nil)
        let overlay = SelectionMarquee(frame: view.bounds)
        overlay.autoresizingMask = [.width, .height]
        var lastDrag: NSEvent?
        var lastRect: NSRect?
        defer { overlay.removeFromSuperview() }

        while let next = window.nextEvent(matching: [.leftMouseDragged, .leftMouseUp],
                                          until: lastDrag == nil ? .distantFuture : Date(timeIntervalSinceNow: 0.05),
                                          inMode: .eventTracking, dequeue: true) ?? lastDrag {
            if next.type == .leftMouseUp, lastDrag == nil { return false }
            let point = view.convert(next.locationInWindow, from: nil)
            if lastDrag == nil {
                guard hypot(point.x - origin.x, point.y - origin.y) >= 3 else { continue }
                window.makeFirstResponder(view)
                view.addSubview(overlay, positioned: .above, relativeTo: nil)
            }
            if next.type == .leftMouseDragged { _ = view.autoscroll(with: next) }
            let end = view.convert(next.locationInWindow, from: nil)
            let rect = NSRect(x: min(origin.x, end.x), y: min(origin.y, end.y),
                              width: max(abs(end.x - origin.x), 1), height: max(abs(end.y - origin.y), 1))
            if lastRect != rect {
                lastRect = rect
                overlay.box = overlay.convert(rect, from: view)
                overlay.needsDisplay = true
                update(rect)
                window.displayIfNeeded()
            }
            if next.type == .leftMouseUp || NSEvent.pressedMouseButtons & 1 == 0 { return true }
            lastDrag = next
        }
        return lastDrag != nil
    }
}
