import Darwin
import XCTest

@_silgen_name("notify_register_dispatch")
private func notifyRegisterDispatch(_ name: UnsafePointer<CChar>, _ token: UnsafeMutablePointer<Int32>, _ queue: DispatchQueue,
   _ handler: @escaping @convention(block) (Int32) -> Void) -> UInt32
@_silgen_name("notify_cancel")
private func notifyCancel(_ token: Int32) -> UInt32
@_silgen_name("notify_post")
private func notifyPost(_ name: UnsafePointer<CChar>) -> UInt32

final class CoreImageAcceptanceWaiter
{
   private let signal = DispatchSemaphore(value: 0)
   private var token: Int32 = 0

   init?(runID: String)
   {
      let name = "com.oxide.compare-core.image-accepted.\(runID)"
      let status = name.withCString
      {
         notifyRegisterDispatch($0, &token, DispatchQueue(label: "com.oxide.compare-core.image-accepted"))
         {
            _ in self.signal.signal()
         }
      }
      guard status == 0 else
      {
         XCTFail("Unable to register image-accepted notification: \(status)")
         return nil
      }
   }

   deinit {notifyCancel(token)}

   func wait(timeout: TimeInterval) -> Bool
   {
      let accepted = signal.wait(timeout: .now() + timeout) == .success
      XCTAssertTrue(accepted, "Timed out waiting for processed visible image mutation")
      return accepted
   }
}

enum CoreDriverArm
{
   static func waitForRunBeginIfRequested() -> Bool
   {
      let environment = ProcessInfo.processInfo.environment
      guard environment["OXIDE_CORE_ARM_DRIVER"] == "1" else {return true}
      guard let runID = environment["OXIDE_CORE_RUN_ID"], !runID.isEmpty else
      {
         XCTFail("OXIDE_CORE_ARM_DRIVER requires OXIDE_CORE_RUN_ID")
         return false
      }

      let signal = DispatchSemaphore(value: 0)
      var token: Int32 = 0
      let begin = "com.oxide.compare-core.run-begin.\(runID)"
      let status = begin.withCString
      {
         notifyRegisterDispatch($0, &token, DispatchQueue(label: "com.oxide.compare-core.driver-arm"))
         {
            _ in signal.signal()
         }
      }
      guard status == 0 else
      {
         XCTFail("Unable to register run-begin notification: \(status)")
         return false
      }
      defer {notifyCancel(token)}
      print("CORE_DRIVER_READY \(runID)")
      let ready = "com.oxide.compare-core.driver-ready.\(runID)"
      guard ready.withCString({notifyPost($0)}) == 0 else
      {
         XCTFail("Unable to post driver-ready notification")
         return false
      }
      let began = signal.wait(timeout: .now() + 180) == .success
      XCTAssertTrue(began, "Timed out waiting for measured app run-begin notification")
      return began
   }
}
