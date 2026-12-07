import UIKit

func makeBenchAdapter(root: PlatformView) throws -> BenchAdapter
{
   UIKitAdapter(root: root)
}

/// The native frameworks load with the process; nothing to start early.
func prewarmBenchAdapter() {}

/// Idiomatic UIKit: one view or control per element, property updates on the
/// main thread, UICollectionView cell reuse and Core Animation keyframe loops.
final class UIKitAdapter: NSObject, BenchAdapter, UICollectionViewDataSource
{
   let framework = "uikit"
   private let root: UIView
   private var container: UIView?
   private var scene: BenchScene?
   private var views = [UIView]()
   private var labels = [UILabel]()
   private var imageViews = [UIImageView]()
   private var switches = [UISwitch]()
   private var sliders = [UISlider]()
   private var progress = [UIProgressView]()
   private var collection: UICollectionView?

   init(root: UIView)
   {
      self.root = root
   }

   func mount(_ scene: BenchScene) throws
   {
      self.scene = scene
      let container = UIView(frame: root.bounds)
      container.backgroundColor = .white
      self.container = container
      switch scene.kind
      {
      case .rects:
         for item in scene.items
         {
            let view = UIView(frame: item.frame)
            view.backgroundColor = item.color
            view.layer.cornerRadius = CGFloat(item.radius)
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
            let clip = UIView(frame: item.frame)
            clip.clipsToBounds = true
            let image = UIImageView(image: BenchResources.shared.images[Int(item.image)])
            image.frame = coverFrame(item)
            clip.addSubview(image)
            container.addSubview(clip)
            imageViews.append(image)
         }
      case .animation, .keyframes:
         let start = CACurrentMediaTime()
         for (index, item) in scene.items.enumerated()
         {
            let card = card(item, scene.texts[index])
            apply(item, to: card)
            if scene.kind == .keyframes {loop(card, index: index, start: start)}
            container.addSubview(card)
            views.append(card)
         }
      case .scroll:
         let layout = UICollectionViewFlowLayout()
         layout.itemSize = CGSize(width: scene.columnWidth, height: scene.rowHeight)
         layout.minimumLineSpacing = 0
         layout.minimumInteritemSpacing = 0
         let collection = UICollectionView(frame: CGRect(x: 0, y: 0, width: scene.columnWidth * CGFloat(scene.columns), height: root.bounds.height), collectionViewLayout: layout)
         collection.backgroundColor = .white
         collection.contentInsetAdjustmentBehavior = .never
         collection.showsVerticalScrollIndicator = false
         collection.register(BenchRowCell.self, forCellWithReuseIdentifier: BenchRowCell.identifier)
         collection.dataSource = self
         container.addSubview(collection)
         self.collection = collection
      case .churn:
         for (item, text) in zip(scene.items, scene.texts)
         {
            let card = churnCard(item, text)
            container.addSubview(card)
            views.append(card)
         }
      }
      root.addSubview(container)
      commit()
   }

   func render(_ scene: BenchScene, time: Double) throws
   {
      switch scene.kind
      {
      case .rects:
         for index in scene.dirty {views[Int(index)].backgroundColor = scene.items[Int(index)].color}
      case .text:
         for index in scene.dirty {labels[Int(index)].text = scene.texts[Int(index)]}
      case .controls:
         for index in scene.dirty.lazy.map(Int.init)
         {
            let item = scene.items[index]
            labels[index].text = scene.texts[index]
            sliders[index].value = item.value
            progress[index].progress = item.value
            if switches[index].isOn != item.on {switches[index].setOn(item.on, animated: true)}
         }
      case .images:
         for index in scene.dirty.lazy.map(Int.init) {imageViews[index].frame = coverFrame(scene.items[index])}
      case .animation:
         for index in scene.dirty.lazy.map(Int.init) {apply(scene.items[index], to: views[index])}
      case .scroll:
         collection?.contentOffset = CGPoint(x: 0, y: scene.scroll)
      case .churn:
         for index in scene.dirty.lazy.map(Int.init)
         {
            let replacement = churnCard(scene.items[index], scene.texts[index])
            container?.insertSubview(replacement, aboveSubview: views[index])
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
      collection = nil
      scene = nil
      views.removeAll()
      labels.removeAll()
      imageViews.removeAll()
      switches.removeAll()
      sliders.removeAll()
      progress.removeAll()
      CATransaction.flush()
   }

   func capture(_ scene: BenchScene, time: Double, to url: URL) throws
   {
      guard let container else {throw BenchError("nothing mounted")}
      let format = UIGraphicsImageRendererFormat()
      format.scale = root.window?.screen.scale ?? UIScreen.main.scale
      format.preferredRange = .standard
      let image = UIGraphicsImageRenderer(bounds: container.bounds, format: format).image {_ in
         _ = container.drawHierarchy(in: container.bounds, afterScreenUpdates: true)
      }
      guard let data = image.pngData() else {throw BenchError("PNG encoding failed")}
      try data.write(to: url)
   }

   func systemDriven(_ kind: BenchKind) -> Bool {kind == .keyframes}

   /// Lays out pending changes and commits the Core Animation transaction now,
   /// so the measured frame includes the work UIKit would do at the end of the
   /// run-loop turn.
   private func commit()
   {
      container?.layoutIfNeeded()
      CATransaction.flush()
   }

   private func label(_ frame: CGRect, _ size: Float, _ text: String) -> UILabel
   {
      let label = UILabel(frame: frame)
      label.font = BenchResources.shared.font(CGFloat(size))
      label.textColor = BenchStyle.textColor
      label.lineBreakMode = .byClipping
      label.text = text
      labels.append(label)
      return label
   }

   private func mountControls(_ item: BenchItem, _ text: String, in container: UIView)
   {
      let rects = ControlLayout.rects(item.frame)
      container.addSubview(label(rects.label, item.font, text))
      let button = UIButton(type: .custom)
      button.frame = rects.button
      button.backgroundColor = BenchStyle.accentColor
      button.layer.cornerRadius = 6
      button.titleLabel?.font = BenchResources.shared.font(BenchStyle.controlFont)
      button.setTitleColor(.white, for: .normal)
      button.setTitle("Send", for: .normal)
      container.addSubview(button)
      let toggle = UISwitch(frame: rects.toggle)
      toggle.frame.origin.x = rects.toggle.maxX - toggle.bounds.width
      toggle.onTintColor = BenchStyle.switchOnColor
      toggle.isOn = item.on
      container.addSubview(toggle)
      switches.append(toggle)
      let slider = UISlider(frame: rects.slider)
      slider.minimumTrackTintColor = BenchStyle.accentColor
      slider.maximumTrackTintColor = BenchStyle.trackColor
      slider.value = item.value
      container.addSubview(slider)
      sliders.append(slider)
      let bar = UIProgressView(progressViewStyle: .default)
      bar.frame = rects.progress
      bar.progressTintColor = BenchStyle.accentColor
      bar.trackTintColor = BenchStyle.trackColor
      bar.progress = item.value
      container.addSubview(bar)
      progress.append(bar)
   }

   private func coverFrame(_ item: BenchItem) -> CGRect
   {
      BenchResources.coverFrame(imageSize: BenchResources.shared.images[Int(item.image)].size, bounds: item.frame.size, scale: CGFloat(item.scale), tx: CGFloat(item.tx), ty: CGFloat(item.ty))
   }

   private func card(_ item: BenchItem, _ text: String) -> UIView
   {
      let card = UIView(frame: item.frame)
      card.backgroundColor = item.color
      card.layer.cornerRadius = CGFloat(item.radius)
      let side = card.bounds.height - 12
      let image = UIImageView(image: BenchResources.shared.images[Int(item.image)])
      image.frame = CGRect(x: 6, y: 6, width: side, height: side)
      image.contentMode = .scaleAspectFill
      image.clipsToBounds = true
      card.addSubview(image)
      let height = CGFloat(item.font) * 1.4
      card.addSubview(label(CGRect(x: side + 12, y: (card.bounds.height - height) / 2, width: max(0, card.bounds.width - side - 18), height: height), item.font, text))
      return card
   }

   private func apply(_ item: BenchItem, to view: UIView)
   {
      view.transform = CGAffineTransform(a: CGFloat(item.scale), b: 0, c: 0, d: CGFloat(item.scale), tx: CGFloat(item.tx), ty: CGFloat(item.ty))
      view.alpha = CGFloat(item.opacity)
   }

   /// Hands the card's loop to Core Animation, which samples the same curve.
   private func loop(_ view: UIView, index: Int, start: CFTimeInterval)
   {
      let samples = (0...60).map {BenchScene.cardState(index: index, time: BenchStyle.animationPeriod * Double($0) / 60)}
      let transform = CAKeyframeAnimation(keyPath: "transform")
      transform.values = samples.map {NSValue(caTransform3D: CATransform3DMakeAffineTransform(CGAffineTransform(a: CGFloat($0.scale), b: 0, c: 0, d: CGFloat($0.scale), tx: CGFloat($0.tx), ty: CGFloat($0.ty))))}
      let opacity = CAKeyframeAnimation(keyPath: "opacity")
      opacity.values = samples.map {NSNumber(value: $0.opacity)}
      let group = CAAnimationGroup()
      group.animations = [transform, opacity]
      group.duration = BenchStyle.animationPeriod
      group.repeatCount = .infinity
      group.beginTime = view.layer.convertTime(start, from: nil)
      view.layer.add(group, forKey: "bench-loop")
   }

   private func churnCard(_ item: BenchItem, _ text: String) -> UIView
   {
      let card = UIView(frame: item.frame)
      card.backgroundColor = item.color
      card.layer.cornerRadius = CGFloat(item.radius)
      let label = UILabel(frame: card.bounds.insetBy(dx: 6, dy: 6))
      label.font = BenchResources.shared.font(CGFloat(item.font))
      label.textColor = BenchStyle.textColor
      label.lineBreakMode = .byClipping
      label.text = text
      card.addSubview(label)
      return card
   }

   func collectionView(_ collectionView: UICollectionView, numberOfItemsInSection section: Int) -> Int
   {
      scene?.items.count ?? 0
   }

   func collectionView(_ collectionView: UICollectionView, cellForItemAt indexPath: IndexPath) -> UICollectionViewCell
   {
      let cell = collectionView.dequeueReusableCell(withReuseIdentifier: BenchRowCell.identifier, for: indexPath) as! BenchRowCell
      if let scene {cell.configure(index: indexPath.item, item: scene.items[indexPath.item], text: scene.texts[indexPath.item])}
      return cell
   }
}

private final class BenchRowCell: UICollectionViewCell
{
   static let identifier = "row"
   private let image = UIImageView()
   private let label = UILabel()

   override init(frame: CGRect)
   {
      super.init(frame: frame)
      let side = frame.height - 16
      image.frame = CGRect(x: 8, y: 8, width: side, height: side)
      image.contentMode = .scaleAspectFill
      image.clipsToBounds = true
      contentView.addSubview(image)
      label.frame = CGRect(x: frame.height, y: (frame.height - 18) / 2, width: frame.width - frame.height - 8, height: 18)
      label.font = BenchResources.shared.font(BenchStyle.controlFont)
      label.textColor = BenchStyle.textColor
      label.lineBreakMode = .byClipping
      contentView.addSubview(label)
   }

   required init?(coder: NSCoder) {fatalError("init(coder:) is unused")}

   func configure(index: Int, item: BenchItem, text: String)
   {
      contentView.backgroundColor = index % 2 == 1 ? BenchStyle.panelColor : .white
      image.image = BenchResources.shared.images[Int(item.image)]
      label.text = text
   }
}
