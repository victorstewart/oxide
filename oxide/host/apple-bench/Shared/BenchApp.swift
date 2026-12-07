import Foundation
#if os(iOS)
import UIKit

final class BenchViewController: UIViewController
{
   override var prefersStatusBarHidden: Bool {true}
   override var prefersHomeIndicatorAutoHidden: Bool {true}

   override func loadView()
   {
      view = UIView(frame: UIScreen.main.bounds)
      view.backgroundColor = .white
   }
}

final class BenchAppDelegate: UIResponder, UIApplicationDelegate
{
   func application(_ application: UIApplication, configurationForConnecting session: UISceneSession, options: UIScene.ConnectionOptions) -> UISceneConfiguration
   {
      let configuration = UISceneConfiguration(name: nil, sessionRole: session.role)
      configuration.delegateClass = BenchSceneDelegate.self
      return configuration
   }
}

final class BenchSceneDelegate: UIResponder, UIWindowSceneDelegate
{
   var window: UIWindow?
   private var driver: BenchDriver?

   func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions)
   {
      guard let scene = scene as? UIWindowScene else {return}
      let window = UIWindow(windowScene: scene)
      let controller = BenchViewController()
      window.rootViewController = controller
      window.makeKeyAndVisible()
      self.window = window
      UIApplication.shared.isIdleTimerDisabled = true
      DispatchQueue.main.async {self.start(root: controller.view)}
   }

   private func start(root: UIView)
   {
      do
      {
         let adapter = try makeBenchAdapter(root: root)
         driver = BenchDriver(adapter: adapter, root: root) {summary in
            let text = UITextView(frame: root.bounds.insetBy(dx: 0, dy: 40))
            text.isEditable = false
            text.font = .monospacedSystemFont(ofSize: 9, weight: .regular)
            text.text = summary
            root.addSubview(text)
         }
         driver?.start()
      }
      catch
      {
         print("OXB_FATAL \(error)")
         exit(1)
      }
   }
}
#else
import AppKit

final class BenchRootView: NSView
{
   override var isFlipped: Bool {true}
}

final class BenchAppDelegate: NSObject, NSApplicationDelegate
{
   static let contentSize = NSSize(width: 1280, height: 800)
   private var window: NSWindow?
   private var driver: BenchDriver?

   func applicationDidFinishLaunching(_ notification: Notification)
   {
      let window = NSWindow(contentRect: NSRect(origin: .zero, size: Self.contentSize), styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
      let root = BenchRootView(frame: NSRect(origin: .zero, size: Self.contentSize))
      root.wantsLayer = true
      root.layer?.backgroundColor = NSColor.white.cgColor
      window.contentView = root
      window.isReleasedWhenClosed = false
      window.center()
      window.makeKeyAndOrderFront(nil)
      NSApp.activate(ignoringOtherApps: true)
      self.window = window
      DispatchQueue.main.async {self.start(root: root, window: window)}
   }

   func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {true}

   private func start(root: NSView, window: NSWindow)
   {
      do
      {
         let adapter = try makeBenchAdapter(root: root)
         window.title = "\(adapter.framework) bench"
         driver = BenchDriver(adapter: adapter, root: root) {summary in
            let scroll = NSScrollView(frame: root.bounds)
            let text = NSTextView(frame: root.bounds)
            text.isEditable = false
            text.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
            text.string = summary
            scroll.documentView = text
            scroll.hasVerticalScroller = true
            root.addSubview(scroll)
         }
         driver?.start()
      }
      catch
      {
         print("OXB_FATAL \(error)")
         exit(1)
      }
   }
}
#endif
