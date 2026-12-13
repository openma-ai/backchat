import AppKit
import CoreGraphics
import Foundation

// Generates a clean geometric dark-mode Mabox Runner app iconset at the path passed in argv[1].
guard CommandLine.arguments.count >= 2 else {
  fputs("Usage: GenerateIcon <output.iconset>\n", stderr)
  exit(1)
}

let iconsetURL = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
try FileManager.default.createDirectory(at: iconsetURL, withIntermediateDirectories: true)

let specs: [(String, Int)] = [
  ("icon_16x16.png", 16),
  ("icon_16x16@2x.png", 32),
  ("icon_32x32.png", 32),
  ("icon_32x32@2x.png", 64),
  ("icon_128x128.png", 128),
  ("icon_128x128@2x.png", 256),
  ("icon_256x256.png", 256),
  ("icon_256x256@2x.png", 512),
  ("icon_512x512.png", 512),
  ("icon_512x512@2x.png", 1024),
]

func renderIcon(size px: Int) -> Data {
  let s = CGFloat(px)
  let rep = NSBitmapImageRep(
    bitmapDataPlanes: nil,
    pixelsWide: px,
    pixelsHigh: px,
    bitsPerSample: 8,
    samplesPerPixel: 4,
    hasAlpha: true,
    isPlanar: false,
    colorSpaceName: .deviceRGB,
    bytesPerRow: 0,
    bitsPerPixel: 0
  )!

  NSGraphicsContext.saveGraphicsState()
  NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
  let ctx = NSGraphicsContext.current!.cgContext

  // Rounded macOS squircle background.
  let inset = s * 0.08
  let rect = CGRect(x: inset, y: inset, width: s - inset * 2, height: s - inset * 2)
  let radius = rect.width * 0.225
  let bgPath = CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil)

  ctx.saveGState()
  ctx.addPath(bgPath)
  ctx.clip()
  let colorSpace = CGColorSpaceCreateDeviceRGB()
  let gradient = CGGradient(
    colorsSpace: colorSpace,
    colors: [
      CGColor(red: 0.14, green: 0.15, blue: 0.19, alpha: 1.0),
      CGColor(red: 0.07, green: 0.08, blue: 0.11, alpha: 1.0),
    ] as CFArray,
    locations: [0.0, 1.0]
  )!
  ctx.drawLinearGradient(
    gradient,
    start: CGPoint(x: s / 2, y: s - inset),
    end: CGPoint(x: s / 2, y: inset),
    options: []
  )
  ctx.restoreGState()

  // Subtle rim highlight.
  ctx.addPath(bgPath)
  ctx.setStrokeColor(CGColor(red: 1, green: 1, blue: 1, alpha: 0.14))
  ctx.setLineWidth(max(1, s * 0.014))
  ctx.strokePath()

  // Isometric Mabox cube faces.
  let cx = s * 0.5
  let cy = s * 0.5
  let r = s * 0.28
  let dx = r * 0.866
  let dy = r * 0.5

  let top = CGPoint(x: cx, y: cy + r)
  let upperRight = CGPoint(x: cx + dx, y: cy + dy)
  let lowerRight = CGPoint(x: cx + dx, y: cy - dy)
  let bottom = CGPoint(x: cx, y: cy - r)
  let lowerLeft = CGPoint(x: cx - dx, y: cy - dy)
  let upperLeft = CGPoint(x: cx - dx, y: cy + dy)
  let center = CGPoint(x: cx, y: cy)

  func fillPoly(_ pts: [CGPoint], color: CGColor) {
    ctx.beginPath()
    ctx.move(to: pts[0])
    for p in pts.dropFirst() { ctx.addLine(to: p) }
    ctx.closePath()
    ctx.setFillColor(color)
    ctx.fillPath()
  }

  fillPoly([top, upperRight, center, upperLeft], color: CGColor(red: 0.34, green: 0.78, blue: 0.98, alpha: 1.0))
  fillPoly([upperLeft, center, bottom, lowerLeft], color: CGColor(red: 0.19, green: 0.53, blue: 0.89, alpha: 1.0))
  fillPoly([upperRight, lowerRight, bottom, center], color: CGColor(red: 0.12, green: 0.36, blue: 0.72, alpha: 1.0))

  // Clean crisp inner seams.
  ctx.setStrokeColor(CGColor(red: 1, green: 1, blue: 1, alpha: 0.35))
  ctx.setLineWidth(max(0.8, s * 0.015))
  ctx.setLineCap(.round)
  for end in [upperLeft, upperRight, bottom] {
    ctx.beginPath()
    ctx.move(to: center)
    ctx.addLine(to: end)
    ctx.strokePath()
  }

  NSGraphicsContext.restoreGraphicsState()
  return rep.representation(using: .png, properties: [:])!
}

for (filename, px) in specs {
  let out = iconsetURL.appendingPathComponent(filename)
  try renderIcon(size: px).write(to: out)
}
