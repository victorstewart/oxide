import Darwin
import Foundation
import QuartzCore
#if os(iOS)
import UIKit
#else
import AppKit
#endif

/// Launch arguments. The host passes these through simctl, devicectl or exec.
struct BenchOptions
{
   let cases: Set<String>
   let capture: Bool
   let threads: Bool
   let exitWhenDone: Bool
   let warmup: Double
   let measure: Double
   let runID: String
   let output: URL

   init(arguments: [String] = CommandLine.arguments)
   {
      func value(_ name: String) -> String?
      {
         guard let index = arguments.firstIndex(of: name), index + 1 < arguments.count else {return nil}
         return arguments[index + 1]
      }
      cases = Set((value("-oxb-cases") ?? "").split(separator: ",").map(String.init))
      capture = arguments.contains("-oxb-capture")
      threads = arguments.contains("-oxb-threads")
      exitWhenDone = arguments.contains("-oxb-exit")
      let quick = arguments.contains("-oxb-quick")
      warmup = quick ? 0.1 : 0.5
      measure = quick ? 0.4 : 2.0
      runID = value("-oxb-run-id") ?? "manual"
      #if os(iOS)
      let base = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].appendingPathComponent("oxb")
      #else
      let base = URL(fileURLWithPath: value("-oxb-output") ?? NSTemporaryDirectory()).appendingPathComponent("oxb")
      #endif
      output = base.appendingPathComponent(runID)
   }
}

/// Process-level counters read at the edges of a measured window.
/// libSystem exports proc_pid_rusage on iOS too, but only the macOS SDK
/// declares it.
@_silgen_name("proc_pid_rusage")
private func processResourceUsage(_ pid: Int32, _ flavor: Int32, _ buffer: UnsafeMutableRawPointer) -> Int32

struct BenchSample
{
   var wall: Double = 0
   var cpu: Double = 0
   var mainCPU: Double = 0
   var energyNJ: UInt64 = 0
   var wakeups: UInt64 = 0
   var footprint: UInt64 = 0
   var graphics: Int64 = 0
   /// Process instructions and cycles, and CPU time in total and on
   /// performance cores (rusage units), from proc_pid_rusage.
   var instructions: UInt64 = 0
   var cycles: UInt64 = 0
   var coreTime: UInt64 = 0
   var performanceTime: UInt64 = 0

   static func now() -> BenchSample
   {
      var sample = BenchSample()
      sample.wall = CACurrentMediaTime()
      sample.mainCPU = Double(clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID)) / 1e9
      var usage = rusage()
      if getrusage(RUSAGE_SELF, &usage) == 0
      {
         func seconds(_ time: timeval) -> Double {Double(time.tv_sec) + Double(time.tv_usec) / 1e6}
         sample.cpu = seconds(usage.ru_utime) + seconds(usage.ru_stime)
      }
      var power = task_power_info_v2()
      if taskInfo(&power, TASK_POWER_INFO_V2)
      {
         #if arch(arm64)
         sample.energyNJ = power.task_energy
         #endif
         sample.wakeups = power.cpu_energy.task_interrupt_wakeups
      }
      var info = task_vm_info_data_t()
      if taskInfo(&info, TASK_VM_INFO)
      {
         sample.footprint = info.phys_footprint
         sample.graphics = info.ledger_tag_graphics_footprint
      }
      var resources = rusage_info_v6()
      let status = processResourceUsage(getpid(), RUSAGE_INFO_V6, &resources)
      if status == 0
      {
         sample.instructions = resources.ri_instructions
         sample.cycles = resources.ri_cycles
         sample.coreTime = resources.ri_user_time + resources.ri_system_time
         sample.performanceTime = resources.ri_user_ptime + resources.ri_system_ptime
      }
      return sample
   }

   /// CPU seconds per thread, keyed by thread id, with the thread's name.
   /// Diagnostic only: read at the window edges when `-oxb-threads` is set.
   static func threadTimes() -> [UInt64: (name: String, seconds: Double)]
   {
      var list: thread_act_array_t?
      var count: mach_msg_type_number_t = 0
      guard task_threads(mach_task_self_, &list, &count) == KERN_SUCCESS, let list else {return [:]}
      defer
      {
         for index in 0..<Int(count) {mach_port_deallocate(mach_task_self_, list[index])}
         vm_deallocate(mach_task_self_, vm_address_t(UInt(bitPattern: list)), vm_size_t(Int(count) * MemoryLayout<thread_t>.stride))
      }
      var result = [UInt64: (name: String, seconds: Double)]()
      for index in 0..<Int(count)
      {
         var identifier = thread_identifier_info_data_t()
         var extended = thread_extended_info_data_t()
         guard threadInfo(list[index], THREAD_IDENTIFIER_INFO, &identifier), threadInfo(list[index], THREAD_EXTENDED_INFO, &extended) else {continue}
         var name = withUnsafeBytes(of: extended.pth_name) {String(decoding: $0.prefix(while: {$0 != 0}), as: UTF8.self)}
         if name.isEmpty, identifier.dispatch_qaddr != 0, let queue = UnsafePointer<UnsafeRawPointer?>(bitPattern: UInt(identifier.dispatch_qaddr))?.pointee
         {
            name = String(cString: __dispatch_queue_get_label(unsafeBitCast(queue, to: DispatchQueue.self)))
         }
         result[identifier.thread_id] = (name.isEmpty ? "thread" : name, Double(extended.pth_user_time + extended.pth_system_time) / 1e9)
      }
      return result
   }

   private static func threadInfo<T>(_ thread: thread_act_t, _ flavor: Int32, _ value: inout T) -> Bool
   {
      var count = mach_msg_type_number_t(MemoryLayout<T>.size / MemoryLayout<natural_t>.size)
      return withUnsafeMutablePointer(to: &value) {$0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {thread_info(thread, thread_flavor_t(flavor), $0, &count)}} == KERN_SUCCESS
   }

   static func footprint() -> UInt64
   {
      var info = task_vm_info_data_t()
      return taskInfo(&info, TASK_VM_INFO) ? info.phys_footprint : 0
   }

   private static func taskInfo<T>(_ value: inout T, _ flavor: Int32) -> Bool
   {
      var count = mach_msg_type_number_t(MemoryLayout<T>.size / MemoryLayout<natural_t>.size)
      return withUnsafeMutablePointer(to: &value) {$0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {task_info(mach_task_self_, task_flavor_t(flavor), $0, &count)}} == KERN_SUCCESS
   }

   /// Seconds since this process was created, from the kernel's start time.
   static func processAge() -> Double
   {
      var info = kinfo_proc()
      var size = MemoryLayout<kinfo_proc>.size
      var name: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
      guard sysctl(&name, 4, &info, &size, nil, 0) == 0 else {return .nan}
      let start = info.kp_proc.p_un.__p_starttime
      return Date().timeIntervalSince1970 - (Double(start.tv_sec) + Double(start.tv_usec) / 1e6)
   }
}

#if os(macOS)
/// WindowServer composites AppKit layers, and its CPU time is not readable from
/// an unprivileged process. `ps` is, so it brackets each run outside the timed window.
enum WindowServerClock
{
   static let pid: String? =
   {
      let output = run(["-axo", "pid=,comm="])
      return output?.split(separator: "\n").first {$0.hasSuffix("/WindowServer")}?.split(separator: " ").first.map(String.init)
   }()

   static func seconds() -> Double?
   {
      guard let pid, let text = run(["-o", "time=", "-p", pid])?.trimmingCharacters(in: .whitespacesAndNewlines) else {return nil}
      return text.split(separator: ":").reduce(0.0) {total, part in total * 60 + (Double(part) ?? .nan)}
   }

   private static func run(_ arguments: [String]) -> String?
   {
      let process = Process()
      let pipe = Pipe()
      process.executableURL = URL(fileURLWithPath: "/bin/ps")
      process.arguments = arguments
      process.standardOutput = pipe
      guard (try? process.run()) != nil else {return nil}
      let data = pipe.fileHandleForReading.readDataToEndOfFile()
      process.waitUntilExit()
      return String(data: data, encoding: .utf8)
   }
}
#endif

/// Runs the whole battery in this process: mount, warm up, measure, unmount,
/// then the next case. One JSON line per run goes to stdout and results.jsonl.
final class BenchDriver: NSObject
{
   private let adapter: BenchAdapter
   private let root: PlatformView
   private let options: BenchOptions
   private var queue: [BenchRun]
   private var rows = [[String: Any]]()
   private var scene: BenchScene?
   private var link: CADisplayLink?
   private var row = [String: Any]()
   private var frame = 0
   private var runStart = 0.0
   private var measuring = false
   private var window = BenchSample()
   private var work = [Double]()
   private var threadStart = [UInt64: (name: String, seconds: Double)]()
   private var wall = [Double]()
   private var missed = 0
   private var lastTimestamp = 0.0
   private var intervals = 0.0
   private var peakFootprint: UInt64 = 0
   private var serverStart: (Double, Double)?
   private var results: FileHandle?
   private let onFinish: (String) -> Void

   init(adapter: BenchAdapter, root: PlatformView, onFinish: @escaping (String) -> Void)
   {
      self.adapter = adapter
      self.root = root
      self.onFinish = onFinish
      options = BenchOptions()
      queue = BenchRun.battery(filter: options.cases)
      work.reserveCapacity(1_024)
      wall.reserveCapacity(1_024)
      super.init()
   }

   func start()
   {
      _ = BenchResources.shared
      try? FileManager.default.createDirectory(at: options.output.appendingPathComponent("captures"), withIntermediateDirectories: true)
      let path = options.output.appendingPathComponent("results.jsonl")
      FileManager.default.createFile(atPath: path.path, contents: nil)
      results = try? FileHandle(forWritingTo: path)
      emit("OXB_META", meta())
      DispatchQueue.main.async {self.next()}
   }

   private func meta() -> [String: Any]
   {
      var system = utsname()
      uname(&system)
      let model = withUnsafeBytes(of: &system.machine) {String(decoding: $0.prefix {$0 != 0}, as: UTF8.self)}
      let executable = Bundle.main.executableURL.flatMap {try? FileManager.default.attributesOfItem(atPath: $0.path)[.size] as? NSNumber}?.doubleValue ?? .nan
      var fields: [String: Any] = [
         "framework": adapter.framework, "run_id": options.runID, "model": model,
         "os": ProcessInfo.processInfo.operatingSystemVersionString,
         "width": Double(root.bounds.width), "height": Double(root.bounds.height),
         "warmup_s": options.warmup, "measure_s": options.measure,
         "executable_mb": executable / 1_048_576, "baseline_mb": Double(BenchSample.footprint()) / 1_048_576,
         "thermal": ProcessInfo.processInfo.thermalState.rawValue, "low_power": ProcessInfo.processInfo.isLowPowerModeEnabled,
         "baseline_graphics_mb": Double(BenchSample.now().graphics) / 1_048_576,
      ]
      for (key, value) in adapter.launchExtras {fields[key] = value}
      #if os(iOS)
      fields["platform"] = "ios"
      fields["scale"] = Double(root.window?.screen.scale ?? 0)
      fields["max_hz"] = root.window?.screen.maximumFramesPerSecond ?? 0
      #else
      fields["platform"] = "macos"
      fields["scale"] = Double(root.window?.backingScaleFactor ?? 0)
      fields["max_hz"] = root.window?.screen?.maximumFramesPerSecond ?? 0
      #endif
      return fields
   }

   private func emit(_ tag: String, _ fields: [String: Any])
   {
      guard let data = try? JSONSerialization.data(withJSONObject: fields, options: [.sortedKeys]),
            let json = String(data: data, encoding: .utf8) else {return}
      print("\(tag) \(json)")
      fflush(stdout)
      results?.write(Data("\(tag) \(json)\n".utf8))
   }

   private func next()
   {
      guard !queue.isEmpty else {finish(); return}
      let run = queue.removeFirst()
      let scene = BenchScene(run: run, size: root.bounds.size)
      self.scene = scene
      row = ["case": run.kind.rawValue, "tier": run.tierName, "count": scene.items.count]
      do
      {
         let before = BenchSample.now()
         try adapter.mount(scene)
         let after = BenchSample.now()
         row["setup_ms"] = (after.wall - before.wall) * 1_000
         row["setup_cpu_ms"] = (after.cpu - before.cpu) * 1_000
         row["setup_mb"] = Double(Int64(after.footprint) - Int64(before.footprint)) / 1_048_576
         if rows.isEmpty {row["launch_ms"] = BenchSample.processAge() * 1_000 - (CACurrentMediaTime() - after.wall) * 1_000}
         if options.capture
         {
            try adapter.capture(scene, time: 0, to: options.output.appendingPathComponent("captures/\(run.name).png"))
         }
      }
      catch
      {
         fail(error)
         return
      }
      _ = adapter.takeExtras()
      #if os(macOS)
      if let seconds = WindowServerClock.seconds() {serverStart = (seconds, CACurrentMediaTime())}
      #endif
      frame = 0
      runStart = 0
      measuring = false
      work.removeAll(keepingCapacity: true)
      wall.removeAll(keepingCapacity: true)
      missed = 0
      intervals = 0
      peakFootprint = 0
      if run.kind == .idle || adapter.systemDriven(run.kind)
      {
         DispatchQueue.main.asyncAfter(deadline: .now() + options.warmup)
         {
            self.beginWindow()
            DispatchQueue.main.asyncAfter(deadline: .now() + self.options.measure) {self.endRun()}
         }
         return
      }
      if adapter.startFrames({[weak self] timestamp, target in self?.advance(timestamp: timestamp, target: target)}) {return}
      #if os(iOS)
      let link = CADisplayLink(target: self, selector: #selector(tick(_:)))
      #else
      let link = root.displayLink(target: self, selector: #selector(tick(_:)))
      #endif
      link.preferredFrameRateRange = CAFrameRateRange(minimum: 120, maximum: 120, preferred: 120)
      link.add(to: .main, forMode: .common)
      self.link = link
   }

   private func beginWindow()
   {
      do
      {
         if let setup = try adapter.takeDeferredSetup()
         {
            row["setup_ms"] = (row["setup_ms"] as? Double ?? 0) + setup.wall * 1_000
            row["setup_cpu_ms"] = (row["setup_cpu_ms"] as? Double ?? 0) + setup.cpu * 1_000
            row["setup_mb"] = (row["setup_mb"] as? Double ?? 0) + Double(setup.bytes) / 1_048_576
            if row["launch_ms"] != nil {row["launch_ms"] = BenchSample.processAge() * 1_000 - (CACurrentMediaTime() - setup.end) * 1_000}
         }
      }
      catch
      {
         fail(error)
         return
      }
      measuring = true
      _ = adapter.takeExtras()
      if options.threads {threadStart = BenchSample.threadTimes()}
      window = BenchSample.now()
      peakFootprint = window.footprint
   }

   @objc private func tick(_ link: CADisplayLink)
   {
      advance(timestamp: link.timestamp, target: link.targetTimestamp)
   }

   private func advance(timestamp: Double, target: Double)
   {
      guard let scene else {return}
      if runStart == 0 {runStart = timestamp}
      let time = target - runStart
      if measuring
      {
         let interval = target - timestamp
         let gap = timestamp - lastTimestamp
         if interval > 0 {missed += max(0, Int((gap / interval).rounded()) - 1)}
         intervals += interval
      }
      else if time >= options.warmup {beginWindow()}
      lastTimestamp = timestamp
      frame += 1
      let start = CACurrentMediaTime()
      let startCPU = clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID)
      scene.step(frame: frame, time: time)
      do {try adapter.render(scene, time: time)}
      catch
      {
         fail(error)
         return
      }
      guard measuring else {return}
      // Work is main-thread CPU, so a blocked nextDrawable or commit counts as
      // latency (wall) and not as work.
      work.append(Double(clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID) - startCPU) / 1e9)
      wall.append(CACurrentMediaTime() - start)
      if work.count % 16 == 0 {peakFootprint = max(peakFootprint, BenchSample.footprint())}
      if time >= options.warmup + options.measure {endRun()}
   }

   private func endRun()
   {
      link?.invalidate()
      link = nil
      adapter.stopFrames()
      let end = BenchSample.now()
      let seconds = max(end.wall - window.wall, 1e-6)
      row["seconds"] = seconds
      row["frames"] = work.count
      if !work.isEmpty
      {
         let sorted = work.sorted()
         func percentile(_ p: Double) -> Double {sorted[min(sorted.count - 1, Int(Double(sorted.count - 1) * p + 0.5))] * 1_000}
         row["work_p50_ms"] = percentile(0.5)
         row["work_p95_ms"] = percentile(0.95)
         row["work_p99_ms"] = percentile(0.99)
         row["work_max_ms"] = sorted.last! * 1_000
         let walls = wall.sorted()
         row["wall_p50_ms"] = walls[walls.count / 2] * 1_000
         row["wall_p95_ms"] = walls[min(walls.count - 1, Int(Double(walls.count - 1) * 0.95 + 0.5))] * 1_000
         row["hz"] = Double(work.count) / max(intervals, 1e-6)
         row["missed"] = missed
      }
      row["cpu_ms_s"] = (end.cpu - window.cpu) * 1_000 / seconds
      row["main_cpu_ms_s"] = (end.mainCPU - window.mainCPU) * 1_000 / seconds
      row["energy_mw"] = Double(end.energyNJ &- window.energyNJ) / 1e6 / seconds
      row["wakeups_s"] = Double(end.wakeups &- window.wakeups) / seconds
      let cpuSeconds = end.cpu - window.cpu
      row["minstr_s"] = Double(end.instructions &- window.instructions) / 1e6 / seconds
      if cpuSeconds > 0 {row["ghz"] = Double(end.cycles &- window.cycles) / cpuSeconds / 1e9}
      let coreTime = end.coreTime &- window.coreTime
      if coreTime > 0 {row["pcore_pct"] = Double(end.performanceTime &- window.performanceTime) / Double(coreTime) * 100}
      row["footprint_mb"] = Double(window.footprint) / 1_048_576
      row["peak_mb"] = Double(max(peakFootprint, end.footprint)) / 1_048_576
      row["graphics_mb"] = Double(end.graphics) / 1_048_576
      if options.threads
      {
         var threads = [String: Double]()
         for (id, thread) in BenchSample.threadTimes()
         {
            let used = (thread.seconds - (threadStart[id]?.seconds ?? 0)) * 1_000 / seconds
            if used >= 0.5 {threads["\(thread.name)#\(id)", default: 0] += used}
         }
         row["threads"] = threads
      }
      row["thermal"] = ProcessInfo.processInfo.thermalState.rawValue
      for (key, value) in adapter.takeExtras() {row[key] = value}
      #if os(macOS)
      if let (startSeconds, startWall) = serverStart, let seconds = WindowServerClock.seconds()
      {
         row["server_cpu_ms_s"] = (seconds - startSeconds) * 1_000 / max(CACurrentMediaTime() - startWall, 1e-6)
      }
      serverStart = nil
      #endif
      do
      {
         let before = CACurrentMediaTime()
         try adapter.unmount()
         row["teardown_ms"] = (CACurrentMediaTime() - before) * 1_000
      }
      catch {row["error"] = String(describing: error)}
      complete()
   }

   private func fail(_ error: Error)
   {
      link?.invalidate()
      link = nil
      adapter.stopFrames()
      row["error"] = String(describing: error)
      try? adapter.unmount()
      complete()
   }

   private func complete()
   {
      scene = nil
      measuring = false
      emit("OXB", row)
      rows.append(row)
      DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {self.next()}
   }

   private func finish()
   {
      emit("OXB_DONE", ["runs": rows.count, "errors": rows.filter {$0["error"] != nil}.count])
      try? results?.close()
      if options.exitWhenDone {exit(0)}
      onFinish(summary())
   }

   private func summary() -> String
   {
      func number(_ value: Any?, _ digits: Int = 2) -> String
      {
         guard let value = value as? Double, value.isFinite else {return "-"}
         return String(format: "%.\(digits)f", value)
      }
      var lines = ["\(adapter.framework)  \(Int(root.bounds.width))x\(Int(root.bounds.height))pt  \(rows.count) runs", "",
         "case         n     setup  p50   p95   miss  cpu/s   mW     MB"]
      for row in rows
      {
         let name = "\(row["case"] ?? "")-\(row["tier"] ?? "")".padding(toLength: 12, withPad: " ", startingAt: 0)
         if let error = row["error"] {lines.append("\(name) \(error)"); continue}
         let count = String(describing: row["count"] ?? "").padding(toLength: 5, withPad: " ", startingAt: 0)
         lines.append("\(name) \(count) \(number(row["setup_ms"], 1).leftPad(6)) \(number(row["work_p50_ms"]).leftPad(5)) \(number(row["work_p95_ms"]).leftPad(5)) \(String(describing: row["missed"] ?? "-").leftPad(4)) \(number(row["cpu_ms_s"], 0).leftPad(6)) \(number(row["energy_mw"], 0).leftPad(6)) \(number(row["peak_mb"], 0).leftPad(5))")
      }
      return lines.joined(separator: "\n")
   }
}

private extension String
{
   func leftPad(_ width: Int) -> String {count >= width ? self : String(repeating: " ", count: width - count) + self}
}
