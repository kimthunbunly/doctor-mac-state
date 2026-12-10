// Draws the MacState app icon and writes bundle/AppIcon.icns.
// Run: swift scripts/make_icon.swift   (needs Xcode Command Line Tools)
// Original artwork (no SF Symbols: Apple's license forbids them in app icons).
import AppKit

func drawIcon(size s: CGFloat) -> NSBitmapImageRep {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(s), pixelsHigh: Int(s),
                               bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                               colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let ctx = NSGraphicsContext.current!.cgContext
    let u = s / 1024 // design on a 1024 grid

    // macOS icon grid: 824x824 rounded square centred in 1024, radius ~185.
    let inset = 100 * u
    let body = CGRect(x: inset, y: inset, width: s - 2 * inset, height: s - 2 * inset)
    let shape = CGPath(roundedRect: body, cornerWidth: 185 * u, cornerHeight: 185 * u, transform: nil)

    // Soft drop shadow.
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -12 * u), blur: 28 * u,
                  color: NSColor.black.withAlphaComponent(0.35).cgColor)
    ctx.addPath(shape)
    ctx.setFillColor(NSColor.black.cgColor)
    ctx.fillPath()
    ctx.restoreGState()

    // Background gradient: deep blue → teal.
    ctx.saveGState()
    ctx.addPath(shape)
    ctx.clip()
    let colors = [NSColor(srgbRed: 0.05, green: 0.16, blue: 0.38, alpha: 1).cgColor,
                  NSColor(srgbRed: 0.02, green: 0.55, blue: 0.62, alpha: 1).cgColor] as CFArray
    let grad = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: colors, locations: [0, 1])!
    ctx.drawLinearGradient(grad, start: CGPoint(x: body.minX, y: body.maxY),
                           end: CGPoint(x: body.maxX, y: body.minY), options: [])
    // Subtle top highlight.
    let hl = [NSColor.white.withAlphaComponent(0.18).cgColor, NSColor.white.withAlphaComponent(0).cgColor] as CFArray
    let hg = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: hl, locations: [0, 1])!
    ctx.drawLinearGradient(hg, start: CGPoint(x: 0, y: body.maxY), end: CGPoint(x: 0, y: body.midY), options: [])
    ctx.restoreGState()

    let c = CGPoint(x: s / 2, y: s / 2)
    let r = 285 * u

    // Gauge ring: faint full track + bright 75% arc (like a usage meter).
    ctx.setLineCap(.round)
    ctx.setLineWidth(44 * u)
    ctx.setStrokeColor(NSColor.white.withAlphaComponent(0.18).cgColor)
    ctx.addArc(center: c, radius: r, startAngle: 0, endAngle: .pi * 2, clockwise: false)
    ctx.strokePath()
    ctx.setStrokeColor(NSColor(srgbRed: 0.55, green: 1.0, blue: 0.85, alpha: 1).cgColor)
    let start = CGFloat.pi / 2 // 12 o'clock, going clockwise
    ctx.addArc(center: c, radius: r, startAngle: start, endAngle: start - .pi * 1.5, clockwise: true)
    ctx.strokePath()

    // Heartbeat (ECG) line across the middle.
    let pts: [(CGFloat, CGFloat)] = [(-230, 0), (-95, 0), (-55, 70), (-10, -150), (45, 175),
                                     (90, -40), (120, 0), (230, 0)]
    let ecg = CGMutablePath()
    for (i, p) in pts.enumerated() {
        let q = CGPoint(x: c.x + p.0 * u, y: c.y + p.1 * u)
        if i == 0 { ecg.move(to: q) } else { ecg.addLine(to: q) }
    }
    ctx.setShadow(offset: .zero, blur: 18 * u, color: NSColor.white.withAlphaComponent(0.45).cgColor)
    ctx.setLineJoin(.round)
    ctx.setLineWidth(40 * u)
    ctx.setStrokeColor(NSColor.white.cgColor)
    ctx.addPath(ecg)
    ctx.strokePath()

    NSGraphicsContext.restoreGraphicsState()
    return rep
}

let root = URL(fileURLWithPath: CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : ".")
let iconset = FileManager.default.temporaryDirectory.appendingPathComponent("AppIcon.iconset")
try? FileManager.default.removeItem(at: iconset)
try! FileManager.default.createDirectory(at: iconset, withIntermediateDirectories: true)
for base in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let px = CGFloat(base * scale)
        let name = scale == 1 ? "icon_\(base)x\(base).png" : "icon_\(base)x\(base)@2x.png"
        let png = drawIcon(size: px).representation(using: .png, properties: [:])!
        try! png.write(to: iconset.appendingPathComponent(name))
    }
}
// Also keep a 1024 PNG for the README.
try! drawIcon(size: 1024).representation(using: .png, properties: [:])!
    .write(to: root.appendingPathComponent("bundle/AppIcon.png"))
let p = Process()
p.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
p.arguments = ["-c", "icns", iconset.path, "-o", root.appendingPathComponent("bundle/AppIcon.icns").path]
try! p.run()
p.waitUntilExit()
print(p.terminationStatus == 0 ? "wrote bundle/AppIcon.icns and bundle/AppIcon.png" : "iconutil failed")
