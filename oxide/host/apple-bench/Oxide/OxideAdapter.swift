import Metal
import QuartzCore
#if os(iOS)
import UIKit

private final class MetalView: UIView
{
   override class var layerClass: AnyClass {CAMetalLayer.self}
   var metalLayer: CAMetalLayer {layer as! CAMetalLayer}
}
#else
import AppKit

private final class MetalView: NSView
{
   override init(frame: NSRect)
   {
      super.init(frame: frame)
      wantsLayer = true
   }

   required init?(coder: NSCoder) {fatalError("init(coder:) is unused")}

   override func makeBackingLayer() -> CALayer {CAMetalLayer()}
   var metalLayer: CAMetalLayer {layer as! CAMetalLayer}
}
#endif

func makeBenchAdapter(root: PlatformView) throws -> BenchAdapter
{
   try OxideAdapter(root: root)
}

/// Builds the Oxide renderer on a background thread while the app finishes
/// launching, as a product host would; the adapter's oxb_init waits for it.
func prewarmBenchAdapter()
{
   Thread.detachNewThread {autoreleasepool {_ = oxb_prewarm()}}
}

/// Forwards the shared scene to the Oxide runtime and presents through the
/// app-owned CAMetalLayer, as an Oxide product host does.
final class OxideAdapter: BenchAdapter
{
   let framework = "oxide"
   private let view: MetalView
   private var gpu = [Double]()
   private var waits = [Double]()
   private var lastGPUFrame: UInt64 = 0
   let launchExtras: [String: Double]
   private var clock: MetalFrameClock?
   private var clockHz = 0
   private var offered: CAMetalDrawable?
   private var frameHandler: ((Double, Double) -> Void)?
   private var mountPending = false
   private var mountSetup: Result<DeferredSetup, Error>?

   init(root: PlatformView) throws
   {
      guard oxb_item_size() == MemoryLayout<BenchItem>.stride else {throw BenchError("BenchItem layout differs from the Oxide runtime")}
      #if os(iOS)
      let scale = root.window?.screen.scale ?? UIScreen.main.scale
      #else
      let scale = root.window?.backingScaleFactor ?? 2
      #endif
      view = MetalView(frame: root.bounds)
      root.addSubview(view)
      let layer = view.metalLayer
      layer.device = MTLCreateSystemDefaultDevice()
      layer.pixelFormat = .bgra8Unorm
      layer.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
      layer.framebufferOnly = true
      layer.isOpaque = true
      layer.contentsScale = scale
      layer.drawableSize = CGSize(width: root.bounds.width * scale, height: root.bounds.height * scale)
      gpu.reserveCapacity(1_024)
      waits.reserveCapacity(1_024)
      let before = BenchSample.now()
      guard let fontPath = Bundle.main.path(forResource: "NotoSans-VF", ofType: "ttf") else {throw BenchError("NotoSans-VF.ttf is missing from the bundle")}
      let status = oxb_init(Float(root.bounds.width), Float(root.bounds.height), Float(scale), fontPath)
      guard status == 0 else {throw BenchError("oxb_init failed with \(status)")}
      let after = BenchSample.now()
      launchExtras = ["init_ms": (after.wall - before.wall) * 1_000, "init_mb": Double(Int64(after.footprint) - Int64(before.footprint)) / 1_048_576,
         "init_graphics_mb": Double(after.graphics - before.graphics) / 1_048_576, "init_metal_mb": Double(layer.device?.currentAllocatedSize ?? 0) / 1_048_576]
      // CAMetalDisplayLink hands each frame a drawable that is already free, so
      // the main thread never blocks in nextDrawable. It starts with the first
      // animated run: the launch's first frame presents through nextDrawable at
      // once instead of waiting for the link's first update, which favors time
      // to first frame over a second drawable pool (about 15 MB). A capture
      // launch reads every mount frame back synchronously and keeps nextDrawable.
      if !CommandLine.arguments.contains("-oxb-capture")
      {
         #if os(iOS)
         let hz = root.window?.screen.maximumFramesPerSecond ?? UIScreen.main.maximumFramesPerSecond
         #else
         let hz = root.window?.screen?.maximumFramesPerSecond ?? 60
         #endif
         clockHz = hz
      }
   }

   func mount(_ scene: BenchScene) throws
   {
      let status = scene.items.withUnsafeBufferPointer
      {
         oxb_begin(scene.kind.runtimeKind, $0.baseAddress, $0.count, UInt32(scene.columns), Float(scene.columnWidth), Float(scene.rowHeight))
      }
      guard status == 0 else {throw BenchError("oxb_begin failed with \(status)")}
      if scene.usesText
      {
         for index in scene.texts.indices {try setText(scene, index)}
      }
      guard let clock else {return try draw(time: 0)}
      mountPending = true
      mountSetup = nil
      clock.resume()
   }

   func render(_ scene: BenchScene, time: Double) throws
   {
      if !scene.dirty.isEmpty
      {
         let status = scene.items.withUnsafeBufferPointer {items in
            scene.dirty.withUnsafeBufferPointer {oxb_update(items.baseAddress, items.count, $0.baseAddress, $0.count)}
         }
         guard status == 0 else {throw BenchError("oxb_update failed with \(status)")}
         if scene.textsChanged
         {
            for index in scene.dirty {try setText(scene, Int(index))}
         }
      }
      if scene.kind == .scroll {oxb_scroll(Float(scene.scroll))}
      try draw(time: time)
   }

   func unmount() throws
   {
      oxb_end()
   }

   func capture(_ scene: BenchScene, time: Double, to url: URL) throws
   {
      let status = url.path.withCString {oxb_capture($0, time)}
      guard status == 0 else {throw BenchError("oxb_capture failed with \(status)")}
   }

   func takeExtras() -> [String: Double]
   {
      defer
      {
         gpu.removeAll(keepingCapacity: true)
         waits.removeAll(keepingCapacity: true)
      }
      var extras = ["metal_mb": Double(view.metalLayer.device?.currentAllocatedSize ?? 0) / 1_048_576]
      if !gpu.isEmpty
      {
         let sorted = gpu.sorted()
         extras["render_gpu_p50_ms"] = sorted[sorted.count / 2]
         extras["render_gpu_p95_ms"] = sorted[min(sorted.count - 1, sorted.count * 95 / 100)]
      }
      if !waits.isEmpty
      {
         let sorted = waits.sorted()
         extras["drawable_wait_p50_ms"] = sorted[sorted.count / 2] * 1_000
         extras["drawable_wait_p95_ms"] = sorted[min(sorted.count - 1, sorted.count * 95 / 100)] * 1_000
      }
      return extras
   }

   private func setText(_ scene: BenchScene, _ index: Int) throws
   {
      var text = scene.texts[index]
      let status = text.withUTF8 {oxb_set_text(index, $0.baseAddress, $0.count)}
      guard status == 0 else {throw BenchError("oxb_set_text failed with \(status)")}
   }

   func takeDeferredSetup() throws -> DeferredSetup?
   {
      defer {mountSetup = nil}
      return try mountSetup?.get()
   }

   func startFrames(_ frame: @escaping (_ timestamp: Double, _ target: Double) -> Void) -> Bool
   {
      guard clockHz > 0 else {return false}
      let clock = clock ?? MetalFrameClock(layer: view.metalLayer, hz: clockHz) {[weak self] drawable, target, interval in self?.linkFrame(drawable, target: target, interval: interval)}
      self.clock = clock
      frameHandler = frame
      clock.resume()
      return true
   }

   func stopFrames()
   {
      frameHandler = nil
      clock?.pause()
   }

   /// Draws the pending mount frame, timed as setup, or forwards the frame to
   /// the driver.
   private func linkFrame(_ drawable: CAMetalDrawable, target: Double, interval: Double)
   {
      offered = drawable
      defer {offered = nil}
      if mountPending
      {
         mountPending = false
         let before = BenchSample.now()
         do
         {
            try draw(time: 0)
            let after = BenchSample.now()
            mountSetup = .success(DeferredSetup(wall: after.wall - before.wall, cpu: after.cpu - before.cpu, bytes: Int64(after.footprint) - Int64(before.footprint), end: after.wall))
         }
         catch {mountSetup = .failure(error)}
         if frameHandler == nil {clock?.pause()}
         return
      }
      frameHandler?(target - interval, target)
   }

   private func draw(time: Double) throws
   {
      let acquire = CACurrentMediaTime()
      guard let drawable = offered ?? view.metalLayer.nextDrawable() else {throw BenchError("no drawable")}
      offered = nil
      waits.append(CACurrentMediaTime() - acquire)
      let status = oxb_draw(Unmanaged.passUnretained(drawable).toOpaque(), time)
      guard status == 0 else {throw BenchError("oxb_draw failed with \(status)")}
      var frame: UInt64 = 0
      let milliseconds = oxb_gpu_ms(&frame)
      if frame != lastGPUFrame && milliseconds.isFinite && milliseconds > 0
      {
         lastGPUFrame = frame
         gpu.append(milliseconds)
      }
   }
}

/// Paces Oxide frames with CAMetalDisplayLink at a frame latency of two, which
/// hands each update a drawable that is already free. One link serves the whole
/// launch; pausing it between runs keeps a single drawable pool.
private final class MetalFrameClock: NSObject, CAMetalDisplayLinkDelegate
{
   private let link: CAMetalDisplayLink
   private let interval: Double
   private let handler: (CAMetalDrawable, Double, Double) -> Void

   init(layer: CAMetalLayer, hz: Int, handler: @escaping (CAMetalDrawable, Double, Double) -> Void)
   {
      link = CAMetalDisplayLink(metalLayer: layer)
      interval = 1 / Double(max(hz, 1))
      self.handler = handler
      super.init()
      link.preferredFrameRateRange = CAFrameRateRange(minimum: Float(hz), maximum: Float(hz), preferred: Float(hz))
      link.preferredFrameLatency = 2
      link.delegate = self
      link.isPaused = true
      link.add(to: .main, forMode: .common)
   }

   func metalDisplayLink(_ link: CAMetalDisplayLink, needsUpdate update: CAMetalDisplayLink.Update)
   {
      handler(update.drawable, update.targetPresentationTimestamp, interval)
   }

   func resume()
   {
      link.isPaused = false
   }

   func pause()
   {
      link.isPaused = true
   }
}
