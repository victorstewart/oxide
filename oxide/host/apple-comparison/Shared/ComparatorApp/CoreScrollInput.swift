import Foundation

/// Optional raw-input profile owned by the platform adapter. CoreBenchmark
/// drives this only for `-oxide-core-profile scroll-input`; ordinary benchmark
/// cases continue through `CoreSuiteAdapter` unchanged.
protocol CoreScrollInputAdapter: AnyObject
{
   var wakeScrollDriver: (() -> Void)? {get set}
   var wantsScrollFrame: Bool {get}
   func beginScrollInputMeasurement()
   func advanceScrollInput(timestamp: Double, generation: UInt64) throws -> Bool
   func scrollInputReceipt() -> [String: Any]
}

// Preserve the beginning, both releases and the settle interval without
// shifting an array or allocating dictionaries in the measured frame loop.
struct CoreScrollHistory
{
   private struct Point
   {
      let timestamp: UInt64
      let offset: Double
      let row: Int
      let source: String
   }
   private var points = [Point]()
   private(set) var truncated = false
   mutating func reset()
   {
      points.removeAll(keepingCapacity: true)
      points.reserveCapacity(4096)
      truncated = false
   }
   mutating func record(_ timestamp: UInt64, _ offset: Double, _ row: Int, _ source: String)
   {
      guard points.count < 4096 else {truncated = true; return}
      points.append(Point(timestamp: timestamp, offset: offset, row: row, source: source))
   }
   var json: [[String: Any]]
   {
      points.map {["timestamp_ns": $0.timestamp, "offset": $0.offset, "row": $0.row, "source": $0.source]}
   }
}
