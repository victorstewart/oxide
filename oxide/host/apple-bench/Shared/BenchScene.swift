import CoreGraphics
import CoreText
import Foundation
import ImageIO
#if os(iOS)
import UIKit
typealias PlatformView = UIView
typealias PlatformFont = UIFont
typealias PlatformImage = UIImage
typealias PlatformColor = UIColor
#else
import AppKit
typealias PlatformView = NSView
typealias PlatformFont = NSFont
typealias PlatformImage = NSImage
typealias PlatformColor = NSColor
#endif

/// One scene element. The field order and 68-byte layout are shared with
/// `Item` in `runtime/src/lib.rs`; the Oxide adapter checks the size at launch.
struct BenchItem
{
   var x: Float = 0
   var y: Float = 0
   var w: Float = 0
   var h: Float = 0
   var r: Float = 0
   var g: Float = 0
   var b: Float = 0
   var a: Float = 1
   var radius: Float = 0
   var value: Float = 0
   var scale: Float = 1
   var tx: Float = 0
   var ty: Float = 0
   var opacity: Float = 1
   var font: Float = 13
   var image: UInt32 = 0
   var flags: UInt32 = 0

   var frame: CGRect {CGRect(x: CGFloat(x), y: CGFloat(y), width: CGFloat(w), height: CGFloat(h))}
   var color: PlatformColor {srgb(CGFloat(r), CGFloat(g), CGFloat(b), CGFloat(a))}
   var on: Bool {flags & 1 != 0}
}

enum BenchKind: String, CaseIterable
{
   case rects, text, controls, images, animation, keyframes, scroll, churn, idle

   /// Scene kind understood by the Oxide runtime.
   var runtimeKind: UInt32
   {
      switch self
      {
      case .rects: return 0
      case .text: return 1
      case .controls, .idle: return 2
      case .images: return 3
      case .animation, .keyframes: return 4
      case .scroll: return 5
      case .churn: return 6
      }
   }

   var tiers: Int {self == .idle ? 1 : 3}

   var summary: String
   {
      switch self
      {
      case .rects: return "rounded rects, 1/8 recolored per frame"
      case .text: return "single-line labels, 1/8 retexted per frame"
      case .controls: return "label+button+switch+slider+progress cells, 1/8, 1/2 or all updated per frame"
      case .images: return "clipped image tiles, every tile zoomed and panned per frame"
      case .animation: return "image+label cards, app-driven transform and opacity every frame"
      case .keyframes: return "same cards looping; UIKit/AppKit hand the loop to Core Animation"
      case .scroll: return "2,000-row image+label grid scrolled programmatically at 2,400 pt/s"
      case .churn: return "cards, 1/4 destroyed and recreated per frame"
      case .idle: return "static controls screen, nothing changes"
      }
   }
}

struct BenchRun
{
   let kind: BenchKind
   let tier: Int

   var tierName: String {["s", "m", "l"][tier]}
   var name: String {"\(kind.rawValue)-\(tierName)"}

   static func battery(filter: Set<String>) -> [BenchRun]
   {
      BenchKind.allCases.flatMap {kind in (0..<kind.tiers).map {BenchRun(kind: kind, tier: $0)}}
         .filter {filter.isEmpty || filter.contains($0.kind.rawValue) || filter.contains($0.name)}
   }
}

/// Control cell sub-rectangles, identical to `control_rects` in the runtime.
enum ControlLayout
{
   static let cellSize = CGSize(width: 190, height: 104)

   static func rects(_ cell: CGRect) -> (label: CGRect, button: CGRect, toggle: CGRect, slider: CGRect, progress: CGRect)
   {
      let (x, y, w, h) = (cell.minX, cell.minY, cell.width, cell.height)
      return (CGRect(x: x + 8, y: y + 6, width: w - 16, height: 18),
              CGRect(x: x + 8, y: y + 30, width: 72, height: 31),
              CGRect(x: x + w - 59, y: y + 30, width: 51, height: 31),
              CGRect(x: x + 8, y: y + 66, width: w - 16, height: 24),
              CGRect(x: x + 8, y: y + h - 10, width: w - 16, height: 4))
   }
}

func srgb(_ red: CGFloat, _ green: CGFloat, _ blue: CGFloat, _ alpha: CGFloat = 1) -> PlatformColor
{
   #if os(iOS)
   return UIColor(red: red, green: green, blue: blue, alpha: alpha)
   #else
   return NSColor(srgbRed: red, green: green, blue: blue, alpha: alpha)
   #endif
}

enum BenchStyle
{
   static let textColor = srgb(0.12, 0.16, 0.2)
   static let panelColor = srgb(0.94, 0.95, 0.97)
   static let accentColor = srgb(0, 0.48, 1)
   static let trackColor = srgb(0.89, 0.89, 0.91)
   static let switchOnColor = srgb(0.2, 0.78, 0.35)
   static let controlFont: CGFloat = 13
   static let animationPeriod = 2.0
}

/// The scene model and its per-frame mutations. Every framework consumes the
/// same items, strings and dirty sets, so application work is identical.
final class BenchScene
{
   let run: BenchRun
   let size: CGSize
   private(set) var items = [BenchItem]()
   private(set) var texts = [String]()
   /// Items whose state changed in the last `step`.
   private(set) var dirty = [UInt32]()
   private(set) var textsChanged = false
   private(set) var scroll: CGFloat = 0
   private(set) var columns = 1
   private(set) var columnWidth: CGFloat = 0
   private(set) var rowHeight: CGFloat = 0
   private var scrollDistance: CGFloat = 0
   private let pool: [String]

   var kind: BenchKind {run.kind}
   var usesText: Bool {![.rects, .images].contains(kind)}

   init(run: BenchRun, size: CGSize)
   {
      self.run = run
      self.size = size
      pool = BenchScene.makePool()
      build()
   }

   private static func makePool() -> [String]
   {
      let words = ["alpha", "beta", "gamma", "delta", "kappa", "omega", "sigma", "theta", "lambda", "zeta", "orbit", "vector"]
      return (0..<509).map {index in
         let first = words[index % words.count]
         let second = words[(index * 7 + 3) % words.count]
         return "\(first.capitalized) \(String(format: "%04d", index * 37 % 10_000)) \(second)"
      }
   }

   private func grid(cell: CGSize) -> [CGRect]
   {
      let columns = max(1, Int(size.width / cell.width))
      let rows = max(1, Int(size.height / cell.height))
      return (0..<(columns * rows)).map {CGRect(x: CGFloat($0 % columns) * cell.width, y: CGFloat($0 / columns) * cell.height, width: cell.width, height: cell.height)}
   }

   private func hue(_ seed: Int) -> (Float, Float, Float)
   {
      let t = Float(seed % 360) / 360
      func channel(_ offset: Float) -> Float {0.55 + 0.4 * sin(2 * .pi * (t + offset))}
      return (channel(0), channel(0.33), channel(0.67))
   }

   private func item(_ rect: CGRect) -> BenchItem
   {
      BenchItem(x: Float(rect.minX), y: Float(rect.minY), w: Float(rect.width), h: Float(rect.height))
   }

   private func build()
   {
      let tier = run.tier
      switch kind
      {
      case .rects:
         let side = [28.0, 14.0, 8.0][tier]
         items = grid(cell: CGSize(width: side, height: side)).enumerated().map {index, cell in
            var item = item(cell.insetBy(dx: 1, dy: 1))
            (item.r, item.g, item.b) = hue(index * 7)
            item.a = 0.85
            item.radius = index % 2 == 0 ? Float(side) / 4 : 0
            return item
         }
      case .text:
         let font = [14.0, 11.0, 9.0][tier]
         let cell = CGSize(width: [128.0, 97.0, 78.0][tier], height: (font * 1.6).rounded())
         items = grid(cell: cell).map {cell in
            var item = item(CGRect(x: cell.minX + 4, y: cell.minY, width: cell.width - 8, height: cell.height))
            item.font = Float(font)
            return item
         }
         texts = items.indices.map {pool[$0 % pool.count]}
      case .controls, .idle:
         let columns = max(1, Int(size.width / ControlLayout.cellSize.width))
         let cell = CGSize(width: (size.width / CGFloat(columns)).rounded(.down), height: ControlLayout.cellSize.height)
         items = grid(cell: cell).enumerated().map {index, cell in
            var item = item(cell)
            item.font = Float(BenchStyle.controlFont)
            item.value = Float(index % 10) / 10
            item.flags = UInt32(index & 1)
            return item
         }
         texts = items.indices.map {pool[$0 % pool.count]}
      case .images:
         let side = [96.0, 64.0, 32.0][tier]
         items = grid(cell: CGSize(width: side, height: side)).enumerated().map {index, cell in
            var item = item(cell.insetBy(dx: 1, dy: 1))
            item.image = UInt32(index % 4)
            return item
         }
      case .animation, .keyframes:
         let card = [CGSize(width: 160, height: 72), CGSize(width: 120, height: 56), CGSize(width: 88, height: 44)][tier]
         let font = Float([14.0, 12.0, 10.0][tier])
         items = grid(cell: card).enumerated().map {index, cell in
            var item = item(cell.insetBy(dx: 4, dy: 4))
            (item.r, item.g, item.b) = (0.94, 0.95, 0.97)
            item.radius = 10
            item.font = font
            item.image = UInt32(index % 4)
            return item
         }
         texts = items.indices.map {pool[$0 % pool.count]}
         animate(time: 0, all: false)
      case .scroll:
         columns = [1, 2, 4][tier]
         columnWidth = (size.width / CGFloat(columns)).rounded(.down)
         rowHeight = 72
         items = (0..<2_000).map {index in
            var row = BenchItem()
            row.font = Float(BenchStyle.controlFont)
            row.image = UInt32(index % 4)
            return row
         }
         texts = items.indices.map {"Row \($0) · \(pool[$0 % pool.count])"}
         let content = CGFloat((items.count + columns - 1) / columns) * rowHeight
         scrollDistance = max(0, min(content - size.height, 6_000))
      case .churn:
         let card = [CGSize(width: 120, height: 40), CGSize(width: 96, height: 32), CGSize(width: 64, height: 24)][tier]
         let font = Float([13.0, 11.0, 9.0][tier])
         items = grid(cell: card).enumerated().map {index, cell in
            var item = item(cell.insetBy(dx: 2, dy: 2))
            (item.r, item.g, item.b) = hue(index * 11)
            item.radius = 6
            item.font = font
            return item
         }
         texts = items.indices.map {pool[$0 % pool.count]}
      }
      dirty.reserveCapacity(items.count)
   }

   /// Advances the scene to `frame` at `time` seconds and records what changed.
   func step(frame: Int, time: Double)
   {
      dirty.removeAll(keepingCapacity: true)
      textsChanged = false
      switch kind
      {
      case .rects:
         for index in stride(from: frame % 8, to: items.count, by: 8)
         {
            (items[index].r, items[index].g, items[index].b) = hue(index * 7 + frame * 5)
            dirty.append(UInt32(index))
         }
      case .text:
         for index in stride(from: frame % 8, to: items.count, by: 8)
         {
            texts[index] = pool[(index + frame) % pool.count]
            dirty.append(UInt32(index))
         }
         textsChanged = true
      case .controls:
         let divisor = [8, 2, 1][run.tier]
         for index in stride(from: frame % divisor, to: items.count, by: divisor)
         {
            texts[index] = pool[(index + frame) % pool.count]
            items[index].value = Float((index * 13 + frame) % 100) / 100
            items[index].flags = UInt32(((index + frame / 30) & 1))
            dirty.append(UInt32(index))
         }
         textsChanged = true
      case .images:
         for index in items.indices
         {
            let phase = 2 * Double.pi * time / BenchStyle.animationPeriod + Double(index) * 0.3
            items[index].scale = Float(1.15 + 0.15 * sin(phase))
            items[index].tx = Float(0.1 * Double(items[index].w) * sin(phase))
            dirty.append(UInt32(index))
         }
      case .animation, .keyframes:
         animate(time: time, all: true)
      case .scroll:
         let travel = time * 2_400
         let period = max(1, Double(scrollDistance) * 2)
         let position = travel.truncatingRemainder(dividingBy: period)
         scroll = CGFloat(position <= period / 2 ? position : period - position)
      case .churn:
         for index in stride(from: frame % 4, to: items.count, by: 4)
         {
            (items[index].r, items[index].g, items[index].b) = hue(index * 11 + frame * 3)
            texts[index] = pool[(index * 3 + frame) % pool.count]
            dirty.append(UInt32(index))
         }
         textsChanged = true
      case .idle:
         break
      }
   }

   private func animate(time: Double, all: Bool)
   {
      for index in items.indices
      {
         let state = BenchScene.cardState(index: index, time: time)
         items[index].scale = state.scale
         items[index].tx = state.tx
         items[index].ty = state.ty
         items[index].opacity = state.opacity
         if all {dirty.append(UInt32(index))}
      }
   }

   /// The card animation curve, shared by per-frame and keyframe drivers.
   static func cardState(index: Int, time: Double) -> (scale: Float, tx: Float, ty: Float, opacity: Float)
   {
      let phase = 2 * Double.pi * time / BenchStyle.animationPeriod + Double(index) * 0.3
      return (Float(0.92 + 0.06 * sin(phase)), Float(6 * sin(phase)), Float(4 * cos(phase)), Float(0.85 + 0.15 * sin(phase)))
   }
}

/// Shared font and image resources loaded before any timed work.
final class BenchResources
{
   static let shared = BenchResources()

   let fontName: String
   let images: [PlatformImage]
   private var fonts = [CGFloat: PlatformFont]()

   private init()
   {
      guard let url = Bundle.main.url(forResource: "NotoSans-VF", withExtension: "ttf"),
            let provider = CGDataProvider(url: url as CFURL), let font = CGFont(provider),
            let name = font.postScriptName as String? else {fatalError("missing bundled NotoSans-VF.ttf")}
      CTFontManagerRegisterFontsForURL(url as CFURL, .process, nil)
      fontName = name
      images = (0..<4).map {index -> PlatformImage in
         guard let url = Bundle.main.url(forResource: "image-\(index)", withExtension: "png"),
               let source = CGImageSourceCreateWithURL(url as CFURL, nil),
               let decoded = CGImageSourceCreateImageAtIndex(source, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary) else
         {
            fatalError("missing bundled image-\(index).png")
         }
         #if os(iOS)
         return UIImage(cgImage: decoded)
         #else
         return NSImage(cgImage: decoded, size: NSSize(width: decoded.width, height: decoded.height))
         #endif
      }
   }

   func font(_ size: CGFloat) -> PlatformFont
   {
      if let font = fonts[size] {return font}
      guard let font = PlatformFont(name: fontName, size: size) else {fatalError("NotoSans-VF did not register")}
      fonts[size] = font
      return font
   }

   /// The frame an image of `imageSize` takes inside `bounds` when it covers the
   /// bounds and is zoomed by `scale` and panned by `tx`/`ty`, as Oxide's
   /// `ImageView` with `ImageFit::Cover` does.
   static func coverFrame(imageSize: CGSize, bounds: CGSize, scale: CGFloat, tx: CGFloat, ty: CGFloat) -> CGRect
   {
      let base = max(bounds.width / imageSize.width, bounds.height / imageSize.height) * scale
      let size = CGSize(width: imageSize.width * base, height: imageSize.height * base)
      return CGRect(x: (bounds.width - size.width) / 2 + tx, y: (bounds.height - size.height) / 2 + ty, width: size.width, height: size.height)
   }
}

/// What a framework adapter implements. The driver owns timing and metrics.
protocol BenchAdapter: AnyObject
{
   var framework: String {get}
   /// Builds the scene and commits its first frame.
   func mount(_ scene: BenchScene) throws
   /// Applies the scene's dirty state and commits a frame for `time`.
   func render(_ scene: BenchScene, time: Double) throws
   /// Removes the scene and commits the empty screen.
   func unmount() throws
   /// Writes the current frame as a PNG.
   func capture(_ scene: BenchScene, time: Double, to url: URL) throws
   /// True when the framework animates the scene without per-frame app work.
   func systemDriven(_ kind: BenchKind) -> Bool
   /// Framework-specific per-run measurements, reset on read.
   func takeExtras() -> [String: Double]
   /// Framework-specific launch measurements for the meta line.
   var launchExtras: [String: Double] {get}
   /// Starts a framework-owned frame clock that calls `frame` with the frame's
   /// start and target presentation times. False keeps the shared display link.
   func startFrames(_ frame: @escaping (_ timestamp: Double, _ target: Double) -> Void) -> Bool
   func stopFrames()
   /// Mount work a frame-clock adapter finished on its first frame, because
   /// its clock owns the drawables. Nil when mount finished synchronously.
   func takeDeferredSetup() throws -> DeferredSetup?
}

struct DeferredSetup
{
   let wall: Double
   let cpu: Double
   let bytes: Int64
   /// Media time the mount frame finished.
   let end: Double
}

extension BenchAdapter
{
   func systemDriven(_ kind: BenchKind) -> Bool {false}
   func takeExtras() -> [String: Double] {[:]}
   var launchExtras: [String: Double] {[:]}
   func startFrames(_ frame: @escaping (_ timestamp: Double, _ target: Double) -> Void) -> Bool {false}
   func stopFrames() {}
   func takeDeferredSetup() throws -> DeferredSetup? {nil}
}

struct BenchError: Error, CustomStringConvertible
{
   let description: String
   init(_ description: String) {self.description = description}
}
