import XCTest

final class ScrollInputUITests: XCTestCase
{
   func testWindowCoordinateDragReleaseInterruptAndReverse()
   {
      guard CoreDriverArm.waitForRunBeginIfRequested() else {return}
      let armed = ProcessInfo.processInfo.environment["OXIDE_CORE_ARM_DRIVER"] == "1"
      let bundle = ProcessInfo.processInfo.environment["OXIDE_SCROLL_INPUT_BUNDLE"] ?? "com.oxide.comparison.oxidebenchios"
      let app = XCUIApplication(bundleIdentifier: bundle)
      let window = app.windows.firstMatch
      guard window.waitForExistence(timeout: 15) else
      {
         XCTFail("The benchmark window did not appear")
         return
      }
      if armed
      {
         let error = CoreTimedScroll(window.frame)
         XCTAssertNil(error, error?.localizedDescription ?? "")
         return
      }
      let visualReview = ProcessInfo.processInfo.environment["OXIDE_CORE_VISUAL_REVIEW"] == "1"
      if visualReview
      {
         let attachment = XCTAttachment(screenshot: app.screenshot())
         attachment.name = "initial"
         attachment.lifetime = .keepAlways
         add(attachment)
      }

      let start = window.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.74))
      let forward = window.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.30))
      start.press(forDuration: 0, thenDragTo: forward, withVelocity: 2400, thenHoldForDuration: 0)
      if visualReview
      {
         let attachment = XCTAttachment(screenshot: app.screenshot())
         attachment.name = "forward"
         attachment.lifetime = .keepAlways
         add(attachment)
      }

      let reverseStart = window.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.28))
      let reverseEnd = window.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.72))
      reverseStart.press(forDuration: 0, thenDragTo: reverseEnd, withVelocity: 2400, thenHoldForDuration: 0)

      if visualReview
      {
         let attachment = XCTAttachment(screenshot: app.screenshot())
         attachment.name = "reversed"
         attachment.lifetime = .keepAlways
         add(attachment)
      }
   }
}
