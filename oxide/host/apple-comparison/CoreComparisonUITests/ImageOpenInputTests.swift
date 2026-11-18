import Foundation
import XCTest

final class ImageOpenInputTests: XCTestCase
{
   func testFreshImageScreenAcceptsFirstTap() throws
   {
      guard CoreDriverArm.waitForRunBeginIfRequested() else {return}
      let armed = ProcessInfo.processInfo.environment["OXIDE_CORE_ARM_DRIVER"] == "1"
      let side = ProcessInfo.processInfo.environment["OXIDE_SCROLL_INPUT_BUNDLE"] ?? "com.oxide.comparison.oxidebenchios"
      let runID = ProcessInfo.processInfo.environment["OXIDE_CORE_RUN_ID"] ?? UUID().uuidString
      let app = XCUIApplication(bundleIdentifier: side)
      if !armed
      {
         app.launchArguments = ["-oxide-core-case", "images", "-oxide-core-profile", "images-lifecycle", "-oxide-core-run-id", runID, "-oxide-core-review-input"]
         app.launch()
      }
      let window = app.windows.firstMatch
      XCTAssertTrue(window.waitForExistence(timeout: 5))
      if !armed && ProcessInfo.processInfo.environment["OXIDE_CORE_VISUAL_REVIEW"] == "1"
      {
         let before = XCTAttachment(screenshot: app.screenshot())
         before.name = "initial"
         before.lifetime = .keepAlways
         add(before)
      }
      guard let accepted = CoreImageAcceptanceWaiter(runID: runID) else {return}
      window.coordinate(withNormalizedOffset: CGVector(dx: 0.25, dy: 0.35)).tap()
      guard accepted.wait(timeout: 5) else {return}
      if !armed && ProcessInfo.processInfo.environment["OXIDE_CORE_VISUAL_REVIEW"] == "1"
      {
         let after = XCTAttachment(screenshot: app.screenshot())
         after.name = "accepted-image-zoom"
         after.lifetime = .keepAlways
         add(after)
      }
   }
}
