import AppKit
import CoreGraphics
import ImageIO
import UniformTypeIdentifiers

let out = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
let iconset = out.appendingPathComponent("Murmur.iconset")
try FileManager.default.createDirectory(at: iconset, withIntermediateDirectories: true)
let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!
func color(_ hex: UInt32) -> CGColor {
    CGColor(srgbRed: CGFloat((hex >> 16) & 255) / 255, green: CGFloat((hex >> 8) & 255) / 255,
            blue: CGFloat(hex & 255) / 255, alpha: 1)
}

func bird(_ ctx: CGContext, x: CGFloat, y: CGFloat, span: CGFloat, angle: CGFloat, tint: UInt32) {
    ctx.saveGState()
    ctx.translateBy(x: x, y: y)
    ctx.rotate(by: angle)
    ctx.scaleBy(x: span, y: span)
    let p = CGMutablePath()
    p.move(to: CGPoint(x: -1, y: 0.38))
    p.addQuadCurve(to: CGPoint(x: -0.09, y: 0.07), control: CGPoint(x: -0.44, y: 0.34))
    p.addQuadCurve(to: CGPoint(x: 1, y: 0.46), control: CGPoint(x: 0.47, y: 0.62))
    p.addQuadCurve(to: CGPoint(x: 0.21, y: -0.06), control: CGPoint(x: 0.68, y: 0.16))
    p.addQuadCurve(to: CGPoint(x: 0.10, y: -0.29), control: CGPoint(x: 0.18, y: -0.17))
    p.addLine(to: CGPoint(x: -0.12, y: -0.23))
    p.addQuadCurve(to: CGPoint(x: -0.24, y: -0.05), control: CGPoint(x: -0.16, y: -0.12))
    p.addQuadCurve(to: CGPoint(x: -1, y: 0.38), control: CGPoint(x: -0.69, y: -0.04))
    p.closeSubpath()
    ctx.addPath(p)
    ctx.setFillColor(color(tint))
    ctx.fillPath()
    ctx.restoreGState()
}

func draw(_ path: URL, size: Int, tray: Bool = false) throws {
    let ctx = CGContext(data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: size * 4,
                        space: colorSpace, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    let scale = CGFloat(size) / (tray ? 18 : 1024)
    ctx.scaleBy(x: scale, y: scale)
    if tray {
        bird(ctx, x: 8.0, y: 7.0, span: 7.0, angle: -0.12, tint: 0)
        bird(ctx, x: 14.1, y: 12.0, span: 3.3, angle: -0.12, tint: 0)
    } else {
        ctx.saveGState()
        ctx.setShadow(offset: CGSize(width: 0, height: -16), blur: 28, color: CGColor(gray: 0, alpha: 0.3))
        let shape = CGPath(roundedRect: CGRect(x: 92, y: 92, width: 840, height: 840), cornerWidth: 196, cornerHeight: 196, transform: nil)
        ctx.setFillColor(color(0x101a37)); ctx.addPath(shape); ctx.fillPath(); ctx.restoreGState()
        ctx.saveGState(); ctx.addPath(shape); ctx.clip()
        let gradient = CGGradient(colorsSpace: colorSpace, colors: [color(0x386577), color(0x1d2a50), color(0x101831)] as CFArray, locations: [0, 0.52, 1])!
        ctx.drawLinearGradient(gradient, start: CGPoint(x: 850,y: 940), end: CGPoint(x: 170,y: 108), options: [.drawsBeforeStartLocation,.drawsAfterEndLocation]); ctx.restoreGState()
        bird(ctx, x: 723, y: 734, span: 84, angle: 0.12, tint: 0xb1e4dc)
        bird(ctx, x: 533, y: 680, span: 63, angle: -0.15, tint: 0x95d6ce)
        bird(ctx, x: 658, y: 554, span: 143, angle: 0.12, tint: 0xbcebe2)
        bird(ctx, x: 333, y: 502, span: 79, angle: -0.16, tint: 0x8bcac7)
        bird(ctx, x: 447, y: 356, span: 219, angle: 0.11, tint: 0xf1fff9)
    }
    let png = CGImageDestinationCreateWithURL(path as CFURL, UTType.png.identifier as CFString, 1, nil)!
    CGImageDestinationAddImage(png, ctx.makeImage()!, nil)
    if !CGImageDestinationFinalize(png) { throw CocoaError(.fileWriteUnknown) }
}
for size in [16, 32, 128, 256, 512] {
    try draw(iconset.appendingPathComponent("icon_\(size)x\(size).png"), size: size)
    try draw(iconset.appendingPathComponent("icon_\(size)x\(size)@2x.png"), size: size * 2)
}
try draw(out.appendingPathComponent("MenuBarTemplate.png"), size: 18, tray: true)
try draw(out.appendingPathComponent("MenuBarTemplate@2x.png"), size: 36, tray: true)
