import UIKit
import os.signpost

protocol UIKitScrollInputWitnessSink: AnyObject
{
   func witness(touch: UITouch, phase: UInt32, in window: UIWindow)
}

private final class UIKitScrollInputWindow: UIWindow
{
   weak var scrollInputWitnessSink: UIKitScrollInputWitnessSink?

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
            scrollInputWitnessSink?.witness(touch: touch, phase: phase, in: self)
         }
      }
      super.sendEvent(event)
   }
}

func makeCoreComparisonWindow(frame: CGRect) -> UIWindow
{
   CommandLine.arguments.contains("scroll-input") ? UIKitScrollInputWindow(frame: frame) : UIWindow(frame: frame)
}

func installUIKitScrollInputWitness(_ sink: UIKitScrollInputWitnessSink, window: UIWindow)
{
   (window as? UIKitScrollInputWindow)?.scrollInputWitnessSink = sink
}
