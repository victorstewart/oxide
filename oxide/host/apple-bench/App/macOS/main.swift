import AppKit

prewarmBenchAdapter()
let delegate = BenchAppDelegate()
NSApplication.shared.delegate = delegate
NSApplication.shared.setActivationPolicy(.regular)
NSApplication.shared.run()
