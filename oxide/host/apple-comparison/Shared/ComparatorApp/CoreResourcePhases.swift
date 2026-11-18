import Darwin
import QuartzCore
import UIKit

enum CoreLaunchClock
{
   static var entry: Double = 0
   static func markEntry() {entry = CACurrentMediaTime()}
}

enum CoreWorkloadProfile: String
{
   case baseline
   case scrollInput = "scroll-input"
   case imagesLifecycle = "images-lifecycle"
   case localCapacity = "local-capacity"

   static func requested(for name: String) throws -> Self
   {
      let args = CommandLine.arguments
      guard let index = args.firstIndex(of: "-oxide-core-profile") else {return .baseline}
      guard index + 1 < args.count, let profile = Self(rawValue: args[index + 1]),
            profile == .baseline || (name, profile) == ("images", .imagesLifecycle)
               || (name, profile) == ("local", .localCapacity) || (name, profile) == ("scroll", .scrollInput) else
      {
         throw NSError(domain: "CoreProfile", code: 1, userInfo: [NSLocalizedDescriptionKey: "Profile does not match the selected workload"])
      }
      return profile
   }
}

protocol CoreImageLifecycle: AnyObject
{
   // Pages 0 and 1 use fixture PNGs [0, 1] and [2, 3]. Nil releases the page.
   func selectImagePage(_ page: Int?) throws
}

struct CorePhaseStep
{
   let index: Int
   let cycle: Int
   let name: String
   let start: Double
   let expected: Int
   let sequence: Int
   let deadline: Double
   let next: Double
   let page: Int?

   static func current(_ profile: CoreWorkloadProfile, _ elapsed: Double, duration: Double) -> Self
   {
      let time = min(max(0, elapsed), duration.nextDown)
      if profile == .imagesLifecycle
      {
         let width = duration / 5
         let i = min(4, Int(time / width))
         return Self(index: i, cycle: 0, name: ["cold-open", "reveal", "leave", "revisit", "settled"][i],
                     start: Double(i) * width, expected: i == 4 ? 0 : 1, sequence: min(i, 3),
                     deadline: Double(i) * width, next: Double(i + 1) * width, page: [0, 1, nil, 0, 0][i])
      }
      let cycle = Int(time / 20)
      let i = min(4, Int((time - Double(cycle * 20)) / 4))
      let start = Double(cycle * 20 + 4 * i)
      let hz = [0, 10, 30, 60, 0][i]
      let base = cycle * 400 + [0, 0, 40, 160, 400][i]
      let step = min(4 * hz - 1, Int((time - start) * Double(hz)))
      return Self(index: i, cycle: cycle, name: ["idle", "sparse-10hz", "burst-30hz", "burst-60hz", "settled"][i],
                  start: start, expected: hz * 4, sequence: hz == 0 ? base - 1 : base + step,
                  deadline: hz == 0 ? start : start + Double(step) / Double(hz),
                  next: hz == 0 ? start + 4 : start + Double(step + 1) / Double(hz), page: nil)
   }
}

private struct CoreProcessSample
{
   let at = CACurrentMediaTime()
   var cpu: Double?
   var footprint: UInt64?
   var wakeups: UInt64?

   init(enabled: Bool)
   {
      guard enabled else {return}
      var usage = rusage()
      if getrusage(RUSAGE_SELF, &usage) == 0
      {
         cpu = Double(usage.ru_utime.tv_sec + usage.ru_stime.tv_sec) * 1000
            + Double(usage.ru_utime.tv_usec + usage.ru_stime.tv_usec) / 1000
      }
      var vm = task_vm_info_data_t()
      if Self.sample(TASK_VM_INFO, &vm) {footprint = UInt64(vm.phys_footprint)}
      var power = task_power_info_data_t()
      if Self.sample(TASK_POWER_INFO, &power) {wakeups = power.task_interrupt_wakeups}
   }

   private static func sample<T>(_ flavor: Int32, _ value: inout T) -> Bool
   {
      var count = mach_msg_type_number_t(MemoryLayout<T>.size / MemoryLayout<integer_t>.size)
      return withUnsafeMutablePointer(to: &value)
      {
         pointer in pointer.withMemoryRebound(to: integer_t.self, capacity: Int(count))
         {task_info(mach_task_self_, task_flavor_t(flavor), $0, &count) == KERN_SUCCESS}
      }
   }
}

// Samples only at phase boundaries and on the existing diagnostic memory timer.
// An idle hold has no per-frame instrumentation or display-link callbacks.
final class CoreResourcePhases
{
   private var step: CorePhaseStep?
   private var opening: CoreProcessSample?
   private var count = 0
   private var peak: UInt64 = 0
   private var observedQuiescence: Double?
   private(set) var lastSequence = -1
   private(set) var results = [[String: Any]]()

   func enter(_ current: CorePhaseStep, sample: Bool)
   {
      guard step?.index != current.index || step?.cycle != current.cycle else {return}
      let boundary = CoreProcessSample(enabled: sample)
      close(boundary)
      step = current
      opening = boundary
      count = 0
      peak = boundary.footprint ?? 0
      observedQuiescence = nil
   }

   func submitted(_ sequence: Int)
   {
      lastSequence = sequence
      count += 1
   }

   func sampleFootprint(_ bytes: UInt64) {if step != nil {peak = max(peak, bytes)}}
   func observeIdle(_ milliseconds: Double)
   {
      if step?.expected == 0 && observedQuiescence == nil {observedQuiescence = max(0, milliseconds)}
   }

   func finish(sample: Bool)
   {
      close(CoreProcessSample(enabled: sample))
      step = nil
      opening = nil
   }

   private func close(_ end: CoreProcessSample)
   {
      guard let step, let opening else {return}
      var record: [String: Any] = ["name": step.name, "cycle": step.cycle, "started": opening.at,
         "ended": end.at, "expected_updates": step.expected, "submitted_updates": count]
      if let a = opening.cpu, let b = end.cpu {record["app_cpu_ms"] = b - a}
      if let a = opening.wakeups, let b = end.wakeups, b >= a {record["interrupt_wakeups"] = b - a}
      if let a = opening.footprint, let b = end.footprint
      {
         record["start_footprint_bytes"] = a
         record["end_footprint_bytes"] = b
         record["sampled_peak_footprint_bytes"] = max(peak, b)
      }
      if let observedQuiescence {record["deadline_to_link_paused_ms"] = observedQuiescence}
      results.append(record)
   }
}
