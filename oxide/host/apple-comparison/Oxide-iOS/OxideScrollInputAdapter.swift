import Foundation
import Metal
import QuartzCore
import UIKit
import os.signpost

@_silgen_name("oxide_core_scroll_input_init")
private func oxideCoreScrollInputInit() -> Int32
@_silgen_name("oxide_core_scroll_input_touch")
private func oxideCoreScrollInputTouch(_ id: UInt64, _ phase: UInt32, _ x: Float, _ y: Float, _ timestamp: UInt64) -> Int32
@_silgen_name("oxide_core_scroll_input_draw")
private func oxideCoreScrollInputDraw(_ drawable: UnsafeMutableRawPointer, _ timestamp: UInt64) -> Int32
@_silgen_name("oxide_core_scroll_input_offset")
private func oxideCoreScrollInputOffset() -> Float
@_silgen_name("oxide_core_scroll_input_event_count")
private func oxideCoreScrollInputEventCount() -> UInt64
@_silgen_name("oxide_core_scroll_input_wants_frame")
private func oxideCoreScrollInputWantsFrame() -> Int32

private protocol OxideScrollInputSink: AnyObject
{
   func receive(touch: UITouch, phase: UInt32, in window: UIWindow)
}

private final class OxideScrollInputWindow: UIWindow
{
   weak var scrollInputSink: OxideScrollInputSink?

   override func sendEvent(_ event: UIEvent)
   {
      if event.type == .touches
      {
         for touch in event.allTouches ?? []
         {
            let phase: UInt32
            switch touch.phase
            {
            case .began: phase = 0
            case .moved, .stationary: phase = 1
            case .ended: phase = 2
            case .cancelled: phase = 3
            @unknown default: phase = 3
            }
            scrollInputSink?.receive(touch: touch, phase: phase, in: self)
         }
      }
      super.sendEvent(event)
   }
}

func makeCoreComparisonWindow(frame: CGRect) -> UIWindow
{
   CommandLine.arguments.contains("scroll-input") ? OxideScrollInputWindow(frame: frame) : UIWindow(frame: frame)
}

private final class ScrollInputMetalView: UIView
{
   override class var layerClass: AnyClass {CAMetalLayer.self}
}

final class OxideScrollInputAdapter: NSObject, CoreSuiteAdapter, CoreScrollInputAdapter, OxideScrollInputSink
{
   private let layer: CAMetalLayer
   private let log = OSLog(subsystem: "com.oxide.compare-core", category: .pointsOfInterest)
   private let runID: String
   private var phases = ["begin": 0, "move": 0, "stationary": 0, "end": 0, "cancel": 0]
   private var releases = [[String: Any]]()
   private var interruptions = 0
   private var firstTimestamp: UInt64 = 0
   private var lastTimestamp: UInt64 = 0
   private var offsets = CoreScrollHistory()
   var wakeScrollDriver: (() -> Void)?
   var wantsScrollFrame: Bool {touchActive || changedInputTimestamp != 0 || oxideCoreScrollInputWantsFrame() != 0}
   private var inertiaObserved = false
   private var settled = false
   private var measurementStarted = false
   private var touchActive = false
   private var changedInputTimestamp: UInt64 = 0

   init(window: UIWindow) throws
   {
      let arguments = CommandLine.arguments
      let index = arguments.firstIndex(of: "-oxide-core-run-id")
      runID = index.flatMap {$0 + 1 < arguments.count ? arguments[$0 + 1] : nil} ?? ""
      let view = ScrollInputMetalView(frame: CGRect(x: (window.bounds.width - 390) / 2, y: (window.bounds.height - 844) / 2, width: 390, height: 844))
      layer = view.layer as! CAMetalLayer
      layer.device = MTLCreateSystemDefaultDevice()
      layer.pixelFormat = .bgra8Unorm
      layer.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
      layer.framebufferOnly = true
      layer.contentsScale = 3
      layer.drawableSize = CGSize(width: 1170, height: 2532)
      super.init()
      window.rootViewController?.view.addSubview(view)
      guard oxideCoreScrollInputInit() == 0 else {throw CoreProbeError.renderer}
      (window as? OxideScrollInputWindow)?.scrollInputSink = self
   }

   func receive(touch: UITouch, phase: UInt32, in window: UIWindow)
   {
      guard measurementStarted else {return}
      let point = touch.location(in: window)
      let timestamp = UInt64((touch.timestamp * 1_000_000_000).rounded())
      guard timestamp > 0 else {return}
      if phase == 0 && inertiaObserved {interruptions += 1}
      let offsetBefore = oxideCoreScrollInputOffset()
      let result = oxideCoreScrollInputTouch(UInt64(UInt(bitPattern: ObjectIdentifier(touch))), phase, Float(point.x), Float(point.y), timestamp)
      guard result == 0 else {return}
      if phase == 1 && changedInputTimestamp == 0 && oxideCoreScrollInputOffset() != offsetBefore {changedInputTimestamp = timestamp}
      if firstTimestamp == 0 {firstTimestamp = timestamp}
      lastTimestamp = timestamp
      let name = phase == 0 ? "begin" : phase == 1 ? (touch.phase == .stationary ? "stationary" : "move") : phase == 2 ? "end" : "cancel"
      phases[name, default: 0] += 1
      if phase == 0 {touchActive = true}
      if phase == 2 || phase == 3
      {
         touchActive = false
         if phase == 2 {releases.append(["timestamp_ns": timestamp, "offset": Double(oxideCoreScrollInputOffset()), "row": max(0, Int(oxideCoreScrollInputOffset() / 96))])}
      }
      os_signpost(.event, log: log, name: "CoreInput", "phase=%{public}s timestamp_ns=%{public}llu x=%{public}.3f y=%{public}.3f", name, timestamp, point.x, point.y)
      record(timestamp: timestamp, source: "touch")
      wakeScrollDriver?()
   }

   func advanceScrollInput(timestamp: Double, generation: UInt64) throws -> Bool
   {
      guard measurementStarted, wantsScrollFrame else {return false}
      let timestampNS = UInt64((timestamp * 1_000_000_000).rounded())
      guard timestampNS > 0, let drawable = layer.nextDrawable() else {throw CoreProbeError.renderer}
      #if !targetEnvironment(simulator)
      drawable.addPresentedHandler
      {
         [log] presented in
         guard presented.presentedTime != 0 else {return}
         os_signpost(.event, log: log, name: "CorePresented", "generation=%{public}llu time=%{public}.9f", generation, presented.presentedTime)
      }
      #endif
      guard oxideCoreScrollInputDraw(Unmanaged.passUnretained(drawable).toOpaque(), timestampNS) == 0 else {throw CoreProbeError.renderer}
      inertiaObserved = oxideCoreScrollInputWantsFrame() != 0
      settled = !inertiaObserved && phases["end", default: 0] > 0
      if changedInputTimestamp != 0
      {
         os_signpost(.event, log: log, name: "CoreInputChanged", "generation=%{public}llu timestamp_ns=%{public}llu offset=%{public}.3f", generation, changedInputTimestamp, oxideCoreScrollInputOffset())
         changedInputTimestamp = 0
      }
      record(timestamp: timestampNS, source: "frame")
      os_signpost(.event, log: log, name: "CoreMutation", "generation=%{public}llu scheduled=%{public}.9f source=%{public}.9f", generation, timestamp, timestamp)
      os_signpost(.event, log: log, name: "CoreSubmitted", "generation=%{public}llu", generation)
      return true
   }

   func beginScrollInputMeasurement()
   {
      phases = ["begin": 0, "move": 0, "stationary": 0, "end": 0, "cancel": 0]
      releases.removeAll(keepingCapacity: true); interruptions = 0; firstTimestamp = 0; lastTimestamp = 0
      offsets.reset(); inertiaObserved = false; settled = false; touchActive = false; changedInputTimestamp = 0
      measurementStarted = true
   }

   func scrollInputReceipt() -> [String: Any]
   {
      let offset = Double(oxideCoreScrollInputOffset())
      let receipt: [String: Any] = [
         "schema": 1, "run_id": runID, "side": "oxide", "event_count": oxideCoreScrollInputEventCount(),
         "delivered_count": phases.values.reduce(0, +), "first_timestamp_ns": firstTimestamp,
         "last_timestamp_ns": lastTimestamp, "phases": phases, "releases": releases,
         "interruptions": interruptions, "offsets": offsets.json, "truncated_offsets": offsets.truncated, "final_offset": offset,
         "final_row": max(0, Int(offset / 96)), "settled": settled,
      ]
      return receipt
   }

   func render(time: Double, generation: UInt64) throws
   {
      guard let drawable = layer.nextDrawable(),
         oxideCoreScrollInputDraw(Unmanaged.passUnretained(drawable).toOpaque(), UInt64(CACurrentMediaTime() * 1_000_000_000)) == 0 else {throw CoreProbeError.renderer}
   }
   func reset() {}
   func advance(time: Double, generation: UInt64) throws -> Bool {false}
   func nextWakeup(after time: Double) -> Double {.infinity}
   func settle() {}

   private func record(timestamp: UInt64, source: String)
   {
      let offset = Double(oxideCoreScrollInputOffset())
      offsets.record(timestamp, offset, max(0, Int(offset / 96)), source)
   }
}
