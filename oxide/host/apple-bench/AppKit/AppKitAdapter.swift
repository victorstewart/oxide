import AppKit

func makeBenchAdapter(root: PlatformView) throws -> BenchAdapter
{
   AppKitAdapter(root: root)
}

/// The native frameworks load with the process; nothing to start early.
func prewarmBenchAdapter() {}

private final class FlippedView: NSView
{
   override var isFlipped: Bool {true}

   override init(frame: NSRect)
   {
      super.init(frame: frame)
      wantsLayer = true
   }

   required init?(coder: NSCoder) {fatalError("init(coder:) is unused")}
}

/// Idiomatic AppKit: layer-backed views and standard controls, property updates
/// on the main thread, NSCollectionView item reuse and Core Animation loops.
final class AppKitAdapter: NSObject, BenchAdapter, NSCollectionViewDataSource
{
   let framework = "appkit"
   private let root: NSView
   private var container: NSView?
   private var scene: BenchScene?
   private var views = [NSView]()
   private var labels = [NSTextField]()
   private var imageViews = [NSImageView]()
   private var switches = [NSSwitch]()
   private var sliders = [NSSlider]()
   private var progress = [NSProgressIndicator]()
   private var scrollView: NSScrollView?

   init(root: NSView)
   {
      self.root = root
   }

   func mount(_ scene: BenchScene) throws
   {
      self.scene = scene
      let container = FlippedView(frame: root.bounds)
      container.layer?.backgroundColor = NSColor.white.cgColor
      self.container = container
      switch scene.kind
      {
      case .rects:
         for item in scene.items
         {
            let view = FlippedView(frame: item.frame)
            view.layer?.backgroundColor = item.color.cgColor
            view.layer?.cornerRadius = CGFloat(item.radius)
            container.addSubview(view)
            views.append(view)
         }
      case .text:
         for (item, text) in zip(scene.items, scene.texts) {container.addSubview(label(item.frame, item.font, text))}
      case .controls, .idle:
         for (item, text) in zip(scene.items, scene.texts) {mountControls(item, text, in: container)}
      case .images:
         for item in scene.items
         {
            let clip = FlippedView(frame: item.frame)
            clip.clipsToBounds = true
            let image = NSImageView(frame: coverFrame(item))
            image.image = BenchResources.shared.images[Int(item.image)]
            image.imageScaling = .scaleAxesIndependently
            clip.addSubview(image)
            container.addSubview(clip)
            imageViews.append(image)
         }
      case .animation, .keyframes:
         for (item, text) in zip(scene.items, scene.texts)
         {
            let card = card(item, text)
            container.addSubview(card)
            views.append(card)
         }
      case .scroll:
         let layout = NSCollectionViewFlowLayout()
         layout.itemSize = NSSize(width: scene.columnWidth, height: scene.rowHeight)
         layout.minimumLineSpacing = 0
         layout.minimumInteritemSpacing = 0
         let collection = NSCollectionView(frame: NSRect(x: 0, y: 0, width: scene.columnWidth * CGFloat(scene.columns), height: root.bounds.height))
         collection.collectionViewLayout = layout
         collection.backgroundColors = [.white]
         collection.register(BenchRowItem.self, forItemWithIdentifier: BenchRowItem.identifier)
         collection.dataSource = self
         let scroll = NSScrollView(frame: collection.frame)
         scroll.documentView = collection
         scroll.hasVerticalScroller = false
         scroll.drawsBackground = false
         container.addSubview(scroll)
         scrollView = scroll
      case .churn:
         for (item, text) in zip(scene.items, scene.texts)
         {
            let card = churnCard(item, text)
            container.addSubview(card)
            views.append(card)
         }
      }
      root.addSubview(container)
      if scene.kind == .animation || scene.kind == .keyframes
      {
         // AppKit resets layer geometry when views join the window and lay out,
         // so the first transform and the keyframe loops go on afterwards.
         commit()
         let start = CACurrentMediaTime()
         for (index, card) in views.enumerated()
         {
            apply(scene.items[index], to: card)
            if scene.kind == .keyframes {loop(card, index: index, start: start)}
         }
      }
      commit()
   }

   func render(_ scene: BenchScene, time: Double) throws
   {
      switch scene.kind
      {
      case .rects:
         for index in scene.dirty.lazy.map(Int.init) {views[index].layer?.backgroundColor = scene.items[index].color.cgColor}
      case .text:
         for index in scene.dirty.lazy.map(Int.init) {labels[index].stringValue = scene.texts[index]}
      case .controls:
         for index in scene.dirty.lazy.map(Int.init)
         {
            let item = scene.items[index]
            labels[index].stringValue = scene.texts[index]
            sliders[index].doubleValue = Double(item.value)
            progress[index].doubleValue = Double(item.value)
            let state: NSControl.StateValue = item.on ? .on : .off
            if switches[index].state != state {switches[index].state = state}
         }
      case .images:
         for index in scene.dirty.lazy.map(Int.init) {imageViews[index].frame = coverFrame(scene.items[index])}
      case .animation:
         for index in scene.dirty.lazy.map(Int.init) {apply(scene.items[index], to: views[index])}
      case .scroll:
         if let scrollView
         {
            scrollView.contentView.scroll(to: NSPoint(x: 0, y: scene.scroll))
            scrollView.reflectScrolledClipView(scrollView.contentView)
         }
      case .churn:
         for index in scene.dirty.lazy.map(Int.init)
         {
            let replacement = churnCard(scene.items[index], scene.texts[index])
            container?.addSubview(replacement, positioned: .above, relativeTo: views[index])
            views[index].removeFromSuperview()
            views[index] = replacement
         }
      case .keyframes, .idle:
         break
      }
      commit()
   }

   func unmount() throws
   {
      container?.removeFromSuperview()
      container = nil
      scrollView = nil
      scene = nil
      views.removeAll()
      labels.removeAll()
      imageViews.removeAll()
      switches.removeAll()
      sliders.removeAll()
      progress.removeAll()
      root.displayIfNeeded()
      CATransaction.flush()
   }

   func capture(_ scene: BenchScene, time: Double, to url: URL) throws
   {
      guard let container, let layer = container.layer else {throw BenchError("nothing mounted")}
      if scene.kind != .animation && scene.kind != .keyframes
      {
         // cacheDisplay draws controls as on screen; it is converted from the
         // display's color space to sRGB like the Oxide and UIKit captures.
         guard let bitmap = container.bitmapImageRepForCachingDisplay(in: container.bounds) else {throw BenchError("bitmap failed")}
         container.cacheDisplay(in: container.bounds, to: bitmap)
         guard let srgb = bitmap.converting(to: .sRGB, renderingIntent: .default), let data = srgb.representation(using: .png, properties: [:]) else {throw BenchError("PNG encoding failed")}
         try data.write(to: url)
         return
      }
      // cacheDisplay skips layer transforms and opacity, so cards render the
      // presentation layer tree, which includes running keyframes.
      let scale = container.window?.backingScaleFactor ?? 2
      let width = Int(container.bounds.width * scale), height = Int(container.bounds.height * scale)
      guard let space = CGColorSpace(name: CGColorSpace.sRGB),
            let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
      else {throw BenchError("bitmap context failed")}
      context.setFillColor(CGColor(gray: 1, alpha: 1))
      context.fill(CGRect(x: 0, y: 0, width: width, height: height))
      context.scaleBy(x: scale, y: scale)
      if container.isFlipped
      {
         context.translateBy(x: 0, y: container.bounds.height)
         context.scaleBy(x: 1, y: -1)
      }
      (layer.presentation() ?? layer).render(in: context)
      guard let image = context.makeImage(), let data = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]) else {throw BenchError("PNG encoding failed")}
      try data.write(to: url)
   }

   func systemDriven(_ kind: BenchKind) -> Bool {kind == .keyframes}

   /// Runs layout, view display and the Core Animation commit now, the work
   /// AppKit would otherwise do at the end of the run-loop turn.
   private func commit()
   {
      container?.layoutSubtreeIfNeeded()
      container?.displayIfNeeded()
      CATransaction.flush()
   }

   private func label(_ frame: CGRect, _ size: Float, _ text: String) -> NSTextField
   {
      let label = NSTextField(labelWithString: text)
      label.frame = frame
      label.font = BenchResources.shared.font(CGFloat(size))
      label.textColor = BenchStyle.textColor
      label.lineBreakMode = .byClipping
      labels.append(label)
      return label
   }

   private func mountControls(_ item: BenchItem, _ text: String, in container: NSView)
   {
      let rects = ControlLayout.rects(item.frame)
      container.addSubview(label(rects.label, item.font, text))
      let button = NSButton(title: "Send", target: nil, action: nil)
      button.frame = rects.button
      button.bezelColor = BenchStyle.accentColor
      button.font = BenchResources.shared.font(BenchStyle.controlFont)
      container.addSubview(button)
      let toggle = NSSwitch(frame: rects.toggle)
      toggle.state = item.on ? .on : .off
      container.addSubview(toggle)
      switches.append(toggle)
      let slider = NSSlider(value: Double(item.value), minValue: 0, maxValue: 1, target: nil, action: nil)
      slider.frame = rects.slider
      slider.trackFillColor = BenchStyle.accentColor
      container.addSubview(slider)
      sliders.append(slider)
      let bar = NSProgressIndicator(frame: rects.progress)
      bar.style = .bar
      bar.isIndeterminate = false
      bar.minValue = 0
      bar.maxValue = 1
      bar.doubleValue = Double(item.value)
      container.addSubview(bar)
      progress.append(bar)
   }

   private func coverFrame(_ item: BenchItem) -> CGRect
   {
      BenchResources.coverFrame(imageSize: BenchResources.shared.images[Int(item.image)].size, bounds: item.frame.size, scale: CGFloat(item.scale), tx: CGFloat(item.tx), ty: CGFloat(item.ty))
   }

   private func card(_ item: BenchItem, _ text: String) -> NSView
   {
      let card = FlippedView(frame: item.frame)
      card.layer?.backgroundColor = item.color.cgColor
      card.layer?.cornerRadius = CGFloat(item.radius)
      let side = card.bounds.height - 12
      let image = NSImageView(frame: NSRect(x: 6, y: 6, width: side, height: side))
      image.image = BenchResources.shared.images[Int(item.image)]
      image.imageScaling = .scaleProportionallyUpOrDown
      card.addSubview(image)
      let height = CGFloat(item.font) * 1.4
      card.addSubview(label(NSRect(x: side + 12, y: (card.bounds.height - height) / 2, width: max(0, card.bounds.width - side - 18), height: height), item.font, text))
      return card
   }

   /// Scale about the card's center, then translate, whatever anchor AppKit
   /// chose for the view's backing layer.
   private func transform(_ scale: Float, _ tx: Float, _ ty: Float, view: NSView) -> CATransform3D
   {
      let s = CGFloat(scale)
      let anchor = view.layer?.anchorPoint ?? .zero
      let size = view.bounds.size
      // Each geometry-flipped ancestor flips its subtree, so y points down when
      // an odd number of them are flipped.
      var flipped = false
      var ancestor = view.layer?.superlayer
      while let layer = ancestor
      {
         if layer.isGeometryFlipped {flipped.toggle()}
         ancestor = layer.superlayer
      }
      let direction: CGFloat = flipped ? 1 : -1
      let x = (1 - s) * (0.5 - anchor.x) * size.width + CGFloat(tx)
      let y = (1 - s) * (0.5 - anchor.y) * size.height + direction * CGFloat(ty)
      return CATransform3DMakeAffineTransform(CGAffineTransform(a: s, b: 0, c: 0, d: s, tx: x, ty: y))
   }

   private func apply(_ item: BenchItem, to view: NSView)
   {
      view.layer?.transform = transform(item.scale, item.tx, item.ty, view: view)
      view.alphaValue = CGFloat(item.opacity)
   }

   private func loop(_ view: NSView, index: Int, start: CFTimeInterval)
   {
      guard let layer = view.layer else {return}
      let samples = (0...60).map {BenchScene.cardState(index: index, time: BenchStyle.animationPeriod * Double($0) / 60)}
      let transform = CAKeyframeAnimation(keyPath: "transform")
      transform.values = samples.map {NSValue(caTransform3D: self.transform($0.scale, $0.tx, $0.ty, view: view))}
      let opacity = CAKeyframeAnimation(keyPath: "opacity")
      opacity.values = samples.map {NSNumber(value: $0.opacity)}
      let group = CAAnimationGroup()
      group.animations = [transform, opacity]
      group.duration = BenchStyle.animationPeriod
      group.repeatCount = .infinity
      group.beginTime = layer.convertTime(start, from: nil)
      layer.add(group, forKey: "bench-loop")
   }

   private func churnCard(_ item: BenchItem, _ text: String) -> NSView
   {
      let card = FlippedView(frame: item.frame)
      card.layer?.backgroundColor = item.color.cgColor
      card.layer?.cornerRadius = CGFloat(item.radius)
      let label = NSTextField(labelWithString: text)
      label.frame = card.bounds.insetBy(dx: 6, dy: 6)
      label.font = BenchResources.shared.font(CGFloat(item.font))
      label.textColor = BenchStyle.textColor
      label.lineBreakMode = .byClipping
      card.addSubview(label)
      return card
   }

   func collectionView(_ collectionView: NSCollectionView, numberOfItemsInSection section: Int) -> Int
   {
      scene?.items.count ?? 0
   }

   func collectionView(_ collectionView: NSCollectionView, itemForRepresentedObjectAt indexPath: IndexPath) -> NSCollectionViewItem
   {
      let item = collectionView.makeItem(withIdentifier: BenchRowItem.identifier, for: indexPath) as! BenchRowItem
      if let scene {item.configure(index: indexPath.item, height: scene.rowHeight, width: scene.columnWidth, item: scene.items[indexPath.item], text: scene.texts[indexPath.item])}
      return item
   }
}

private final class BenchRowItem: NSCollectionViewItem
{
   static let identifier = NSUserInterfaceItemIdentifier("row")
   private let image = NSImageView()
   private let label = NSTextField(labelWithString: "")

   override func loadView()
   {
      let view = FlippedView(frame: .zero)
      image.imageScaling = .scaleProportionallyUpOrDown
      view.addSubview(image)
      label.font = BenchResources.shared.font(BenchStyle.controlFont)
      label.textColor = BenchStyle.textColor
      label.lineBreakMode = .byClipping
      view.addSubview(label)
      self.view = view
   }

   func configure(index: Int, height: CGFloat, width: CGFloat, item: BenchItem, text: String)
   {
      view.layer?.backgroundColor = (index % 2 == 1 ? BenchStyle.panelColor : .white).cgColor
      image.frame = NSRect(x: 8, y: 8, width: height - 16, height: height - 16)
      image.image = BenchResources.shared.images[Int(item.image)]
      label.frame = NSRect(x: height, y: (height - 18) / 2, width: width - height - 8, height: 18)
      label.stringValue = text
   }
}
