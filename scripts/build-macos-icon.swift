// Run from the repository root with swift scripts/build-macos-icon.swift.
import AppKit

let root = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
let source = root.appendingPathComponent("ipad/PencilDisplay/Assets.xcassets/AppIcon.appiconset/AppIcon.png")
guard let artwork = NSImage(contentsOf: source) else { fatalError("Cannot read \(source.path)") }

let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
let iconset = temp.appendingPathComponent("StrokeSpan.iconset")
try FileManager.default.createDirectory(at: iconset, withIntermediateDirectories: true)
defer { try? FileManager.default.removeItem(at: temp) }

// Keep the iPad artwork intact inside the macOS icon mask and transparent margin.
for points in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let size = points * scale
        let bitmap = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8,
            samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0
        )!
        let graphics = NSGraphicsContext(bitmapImageRep: bitmap)!
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = graphics
        let context = graphics.cgContext
        let factor = CGFloat(size) / 1024
        context.scaleBy(x: factor, y: factor)
        context.interpolationQuality = .high
        let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
        let mask = NSBezierPath(roundedRect: tile, xRadius: 185, yRadius: 185)
        context.saveGState()
        context.setShadow(offset: CGSize(width: 0, height: -12 * factor),
                          blur: 20 * factor, color: NSColor.black.withAlphaComponent(0.25).cgColor)
        NSColor.white.setFill()
        mask.fill()
        context.restoreGState()
        mask.addClip()
        artwork.draw(in: tile, from: .zero, operation: .copy, fraction: 1)
        NSGraphicsContext.restoreGraphicsState()
        let name = "icon_\(points)x\(points)" + (scale == 2 ? "@2x" : "") + ".png"
        try bitmap.representation(using: .png, properties: [:])!.write(to: iconset.appendingPathComponent(name))
    }
}

let tool = Process()
tool.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
tool.arguments = ["-c", "icns", iconset.path, "-o", root.appendingPathComponent("assets/StrokeSpan.icns").path]
try tool.run()
tool.waitUntilExit()
exit(tool.terminationStatus)
