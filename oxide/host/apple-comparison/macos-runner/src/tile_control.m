#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>
#import <mach/mach.h>
#import <sys/resource.h>
#include <stdatomic.h>
#include <string.h>

int32_t oxide_core_init(void);
int32_t oxide_tile_resize(uint32_t width, uint32_t height, float scale);
int32_t oxide_tile_draw(void *drawable, const uint8_t *values, uintptr_t count);
int32_t oxide_tile_capture(void *drawable, const char *path);

static const CGFloat kWidth = 390.0;
static const CGFloat kHeight = 844.0;

static uint64_t ProcessCpuMicros(void)
{
   struct rusage usage = {0};
   if (getrusage(RUSAGE_SELF, &usage) != 0) {return 0;}
   return (uint64_t)usage.ru_utime.tv_sec * 1000000u + (uint64_t)usage.ru_utime.tv_usec
      + (uint64_t)usage.ru_stime.tv_sec * 1000000u + (uint64_t)usage.ru_stime.tv_usec;
}

static uint64_t FootprintBytes(void)
{
   task_vm_info_data_t info = {0};
   mach_msg_type_number_t count = TASK_VM_INFO_COUNT;
   return task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&info, &count) == KERN_SUCCESS ? info.phys_footprint : 0;
}

static CGColorRef TileColor(uint8_t value)
{
   return [NSColor colorWithSRGBRed:(value & 4) ? 1.0 : 0.0 green:(value & 2) ? 1.0 : 0.0
      blue:(value & 1) ? 1.0 : 0.0 alpha:1.0].CGColor;
}

@interface TileMetalView : NSView
@end

@implementation TileMetalView
- (CALayer *)makeBackingLayer {return [CAMetalLayer layer];}
@end

@interface TileControl : NSObject <NSApplicationDelegate>
{
   uint8_t _values[64];
   atomic_ulong _oxidePresentedMutations;
}
@property(nonatomic, strong) NSWindow *window;
@property(nonatomic, strong) NSView *view;
@property(nonatomic, strong) CADisplayLink *displayLink API_AVAILABLE(macos(15.0));
@property(nonatomic, strong) NSTimer *fallbackTimer;
@property(nonatomic, strong) NSMutableArray<CALayer *> *tiles;
@property(nonatomic, strong) NSMutableArray<NSDictionary *> *captureFrames;
@property(nonatomic, copy) NSString *mode;
@property(nonatomic, copy) NSString *output;
@property(nonatomic, copy) NSString *capturePath;
@property(nonatomic) CFTimeInterval origin;
@property(nonatomic) CFTimeInterval measurementStart;
@property(nonatomic) double warmup;
@property(nonatomic) double duration;
@property(nonatomic) uint64_t cpuStart;
@property(nonatomic) uint64_t footprintStart;
@property(nonatomic) uint64_t measurementCpu;
@property(nonatomic) uint64_t measurementFootprint;
@property(nonatomic) double measurementDuration;
@property(nonatomic) NSUInteger displayCallbacks;
@property(nonatomic) NSUInteger submittedMutations;
@property(nonatomic) NSUInteger targetMutations;
@property(nonatomic) NSUInteger hostDisplayTicks;
@property(nonatomic) NSUInteger changedStart;
@property(nonatomic) NSUInteger drainSubmissions;
@property(nonatomic) BOOL warmupComplete;
@property(nonatomic) BOOL visibleThroughout;
@property(nonatomic) BOOL timerFallback;
@property(nonatomic) BOOL finished;
@end

@implementation TileControl
- (void)configureMetalLayer
{
   CAMetalLayer *layer = (CAMetalLayer *)self.view.layer;
   NSScreen *screen = self.window.screen ?: NSScreen.mainScreen;
   CGFloat scale = screen.backingScaleFactor;
   layer.device = MTLCreateSystemDefaultDevice();
   layer.pixelFormat = MTLPixelFormatBGRA8Unorm;
   CGColorSpaceRef colorSpace = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
   layer.colorspace = colorSpace;
   CGColorSpaceRelease(colorSpace);
   layer.contentsScale = scale;
   layer.drawableSize = CGSizeMake(kWidth * scale, kHeight * scale);
   layer.framebufferOnly = YES;
   layer.maximumDrawableCount = 3;
   layer.presentsWithTransaction = NO;
   layer.allowsNextDrawableTimeout = YES;
   oxide_tile_resize((uint32_t)layer.drawableSize.width, (uint32_t)layer.drawableSize.height, (float)scale);
}

- (void)makeTiles
{
   self.tiles = [NSMutableArray arrayWithCapacity:64];
   CALayer *root = self.view.layer;
   root.backgroundColor = TileColor(0);
   root.geometryFlipped = YES;
   for (NSUInteger index = 0; index < 64; index++)
   {
      NSUInteger group = index / 16, local = index % 16;
      CGFloat x = (group % 2 == 0 ? 18.0 : 206.0) + (local % 4) * 39.0;
      CGFloat y = (group < 2 ? 28.0 : 438.0) + (local / 4) * 92.0;
      CALayer *tile = [CALayer layer];
      tile.frame = CGRectMake(x, y, 48.0, 56.0);
      tile.backgroundColor = TileColor(0);
      tile.contentsScale = self.window.screen.backingScaleFactor;
      [root addSublayer:tile];
      [self.tiles addObject:tile];
   }
}

- (void)advanceSequentially
{
   // A late callback advances one state, rather than skipping wall-clock
   // generations. Both implementations therefore receive the same sequence.
   NSUInteger generation = self.submittedMutations;
   NSUInteger first = (generation % 8) * 8;
   self.changedStart = first;
   for (NSUInteger index = first; index < first + 8; index++)
   {
      _values[index] = (uint8_t)((generation / 8 + index % 7 + 1) % 8);
   }
}

- (BOOL)submitMutation
{
   [self advanceSequentially];
   if ([self.mode isEqualToString:@"ca"])
   {
      [CATransaction begin];
      [CATransaction setDisableActions:YES];
      for (NSUInteger index = self.changedStart; index < self.changedStart + 8; index++) {self.tiles[index].backgroundColor = TileColor(_values[index]);}
      [CATransaction commit];
      return YES;
   }
   CAMetalLayer *layer = (CAMetalLayer *)self.view.layer;
   id<CAMetalDrawable> drawable = [layer nextDrawable];
   if (!drawable) {return NO;}
   BOOL measured = self.measurementStart != 0.0;
   [drawable addPresentedHandler:^(id<MTLDrawable> value) {
      if (measured && value.presentedTime > 0.0) {atomic_fetch_add_explicit(&self->_oxidePresentedMutations, 1, memory_order_relaxed);}
   }];
   return oxide_tile_draw((__bridge void *)drawable, _values, 64) == 0;
}

- (NSString *)capturePathFor:(NSString *)state
{
   return [[self.capturePath stringByDeletingPathExtension] stringByAppendingFormat:@"-%@.png", state];
}

- (void)recordCapture:(NSString *)state path:(NSString *)path written:(BOOL)written scope:(NSString *)scope
{
   NSBitmapImageRep *image = written ? [[NSBitmapImageRep alloc] initWithData:[NSData dataWithContentsOfFile:path]] : nil;
   [self.captureFrames addObject:@{@"state": state, @"available": @(written && image != nil), @"path": path,
      @"width": @(image.pixelsWide), @"height": @(image.pixelsHigh), @"scope": scope}];
}

- (void)drawReferenceFrame:(NSUInteger)state named:(NSString *)name
{
   if (!self.capturePath.length) {return;}
   // This full replay is post-measurement only. The timed CA path above mutates
   // exactly the eight properties selected by the shared generation.
   memset(_values, 0, sizeof(_values));
   for (NSUInteger generation = 0; generation <= state; generation++)
   {
      NSUInteger first = (generation % 8) * 8;
      for (NSUInteger index = first; index < first + 8; index++) {_values[index] = (uint8_t)((generation / 8 + index % 7 + 1) % 8);}
   }
   NSString *path = [self capturePathFor:name];
   if ([self.mode isEqualToString:@"ca"])
   {
      [CATransaction begin];
      [CATransaction setDisableActions:YES];
      for (NSUInteger index = 0; index < self.tiles.count; index++) {self.tiles[index].backgroundColor = TileColor(_values[index]);}
      [CATransaction commit];
      [CATransaction flush];
      NSBitmapImageRep *image = [self.view bitmapImageRepForCachingDisplayInRect:self.view.bounds];
      [self.view cacheDisplayInRect:self.view.bounds toBitmapImageRep:image];
      NSBitmapImageRep *normalized = [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:NULL pixelsWide:image.pixelsWide pixelsHigh:image.pixelsHigh
         bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace bitmapFormat:0
         bytesPerRow:0 bitsPerPixel:0];
      [NSGraphicsContext saveGraphicsState];
      [NSGraphicsContext setCurrentContext:[NSGraphicsContext graphicsContextWithBitmapImageRep:normalized]];
      CGContextRef context = NSGraphicsContext.currentContext.CGContext;
      CGContextTranslateCTM(context, 0.0, image.pixelsHigh);
      CGContextScaleCTM(context, 1.0, -1.0);
      [image drawInRect:NSMakeRect(0.0, 0.0, image.pixelsWide, image.pixelsHigh)];
      [NSGraphicsContext restoreGraphicsState];
      BOOL written = [[normalized representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:path atomically:YES];
      [self recordCapture:name path:path written:written scope:@"post-composite visible Core Animation layer cache; excluded from measurement"];
      return;
   }
   id<CAMetalDrawable> drawable = [(CAMetalLayer *)self.view.layer nextDrawable];
   if (drawable)
   {
      oxide_tile_draw((__bridge void *)drawable, _values, 64);
      BOOL written = oxide_tile_capture((__bridge void *)drawable, path.fileSystemRepresentation) == 0;
      [self recordCapture:name path:path written:written scope:@"live CAMetalDrawable post-submit readback; excluded from measurement"];
   }
}

- (void)writeReceipt
{
   BOOL visible = self.window.visible && (self.window.occlusionState & NSWindowOcclusionStateVisible) != 0;
   NSDictionary *receipt = @{
      @"schema": @1, @"workload": @"opaque-tiles-64-eight-updates", @"mode": self.mode,
      @"execution": @"foreground-appkit", @"duration_seconds": @(self.measurementDuration),
      @"cpu_us": @(self.measurementCpu), @"footprint_warm": @(self.footprintStart),
      @"footprint_end": @(self.measurementFootprint),
      @"footprint_delta_bytes": @((int64_t)self.measurementFootprint - (int64_t)self.footprintStart),
      @"display_callbacks": @(self.displayCallbacks), @"mutation_target": @(self.targetMutations),
      @"submitted_mutations": @(self.submittedMutations), @"post_measurement_static_submissions": @(self.drainSubmissions),
      @"frame_driver": self.timerFallback ? @"timer-fallback" : @"display-link",
      // Core Animation does not expose a matching per-layer presentation
      // callback. Never report display-link callbacks as actual presentation.
      @"actual_presented_mutations": [self.mode isEqualToString:@"oxide"] ? @(atomic_load_explicit(&self->_oxidePresentedMutations, memory_order_relaxed)) : [NSNull null],
      @"presentation_timestamp_available": @NO,
      @"visible_at_finish": @(visible), @"visible_throughout_measurement": @(self.visibleThroughout),
      @"backing_scale": @(self.window.screen.backingScaleFactor),
      @"drawable_pixels": @[@((NSInteger)llround(kWidth * self.window.screen.backingScaleFactor)), @((NSInteger)llround(kHeight * self.window.screen.backingScaleFactor))],
      @"captures": self.captureFrames
   };
   NSData *data = [NSJSONSerialization dataWithJSONObject:receipt options:NSJSONWritingPrettyPrinted error:nil];
   [data writeToFile:self.output atomically:YES];
   [NSApp terminate:nil];
}

- (void)finish
{
   if (self.finished) {return;}
   self.finished = YES;
   [self.displayLink invalidate];
   [self.fallbackTimer invalidate];
   self.measurementDuration = CACurrentMediaTime() - self.measurementStart;
   self.measurementCpu = ProcessCpuMicros() - self.cpuStart;
   self.measurementFootprint = FootprintBytes();
   [self captureAfterDrain:CACurrentMediaTime() + 2.0];
}

- (void)captureAfterDrain:(CFTimeInterval)deadline
{
   // Changing framebufferOnly replaces the layer's drawable pool. Keep the
   // timed pool intact until presentation completes or the bounded drain ends.
   BOOL oxide = [self.mode isEqualToString:@"oxide"];
   if (oxide && atomic_load_explicit(&_oxidePresentedMutations, memory_order_relaxed) < self.submittedMutations && CACurrentMediaTime() < deadline)
   {
      // Recycle up to one drawable pool of the unchanged final state. Some
      // devices dispatch presented handlers only as drawables are retired.
      CAMetalLayer *layer = (CAMetalLayer *)self.view.layer;
      if (self.drainSubmissions < layer.maximumDrawableCount)
      {
         id<CAMetalDrawable> tail = [layer nextDrawable];
         if (tail && oxide_tile_draw((__bridge void *)tail, _values, 64) == 0) {self.drainSubmissions += 1;}
      }
      dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(0.02 * NSEC_PER_SEC)), dispatch_get_main_queue(), ^{
         [self captureAfterDrain:deadline];
      });
      return;
   }
   if (oxide && self.capturePath.length) {((CAMetalLayer *)self.view.layer).framebufferOnly = NO;}
   [self drawReferenceFrame:0 named:@"initial"];
   [self drawReferenceFrame:1 named:@"changed"];
   [self drawReferenceFrame:0 named:@"restored"];
   [self writeReceipt];
}

- (void)frameAt:(CFTimeInterval)target
{
   if (self.finished) {return;}
   if (self.measurementStart == 0.0)
   {
      if (!self.window.visible || !(self.window.occlusionState & NSWindowOcclusionStateVisible)) {return;}
      if (!self.warmupComplete)
      {
         if ([self submitMutation]) {self.submittedMutations += 1;}
         return;
      }
      memset(_values, 0, sizeof(_values));
      if ([self.mode isEqualToString:@"ca"])
      {
         [CATransaction begin];
         [CATransaction setDisableActions:YES];
         for (CALayer *tile in self.tiles) {tile.backgroundColor = TileColor(0);}
         [CATransaction commit];
         [CATransaction flush];
      }
      self.displayCallbacks = 0;
      self.submittedMutations = 0;
      self.visibleThroughout = YES;
      self.measurementStart = CACurrentMediaTime();
      self.cpuStart = ProcessCpuMicros();
      self.footprintStart = FootprintBytes();
   }
   self.displayCallbacks += 1;
   if ([self submitMutation]) {self.submittedMutations += 1;}
   if (self.submittedMutations == self.targetMutations) {[self finish];}
}

- (void)tick:(CADisplayLink *)link API_AVAILABLE(macos(15.0))
{
   self.hostDisplayTicks += 1;
   [self frameAt:link.targetTimestamp];
}

- (void)fallbackTick:(NSTimer *)timer
{
   (void)timer;
   [self frameAt:CACurrentMediaTime()];
}

- (void)applicationDidFinishLaunching:(NSNotification *)notification
{
   (void)notification;
   self.mode = NSProcessInfo.processInfo.environment[@"OXIDE_MAC_TILE_MODE"];
   self.output = NSProcessInfo.processInfo.environment[@"OXIDE_MAC_OUTPUT"];
   self.capturePath = NSProcessInfo.processInfo.environment[@"OXIDE_MAC_CAPTURE"] ?: @"";
   self.warmup = [NSProcessInfo.processInfo.environment[@"OXIDE_MAC_WARMUP"] doubleValue];
   self.duration = [NSProcessInfo.processInfo.environment[@"OXIDE_MAC_DURATION"] doubleValue];
   if (self.warmup <= 0.0) {self.warmup = 2.0;}
   if (self.duration <= 0.0) {self.duration = 4.0;}
   self.captureFrames = [NSMutableArray arrayWithCapacity:3];
   NSRect frame = NSMakeRect(0.0, 0.0, kWidth, kHeight);
   self.window = [[NSWindow alloc] initWithContentRect:frame styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable backing:NSBackingStoreBuffered defer:NO];
   self.window.collectionBehavior = NSWindowCollectionBehaviorMoveToActiveSpace;
   [[NSNotificationCenter defaultCenter] addObserverForName:NSWindowDidChangeOcclusionStateNotification object:self.window queue:nil usingBlock:^(NSNotification *note) {
      if (self.measurementStart != 0.0 && !self.finished && !(self.window.occlusionState & NSWindowOcclusionStateVisible)) {self.visibleThroughout = NO;}
   }];
   self.window.title = [NSString stringWithFormat:@"Opaque tiles %@", self.mode];
   self.view = [self.mode isEqualToString:@"oxide"] ? [[TileMetalView alloc] initWithFrame:frame] : [[NSView alloc] initWithFrame:frame];
   self.view.wantsLayer = YES;
   self.window.contentView = self.view;
   [self.window center]; [self.window makeKeyAndOrderFront:nil]; [NSApp activateIgnoringOtherApps:YES];
   if ([self.mode isEqualToString:@"oxide"])
   {
      if (oxide_core_init() != 0) {abort();}
      [self configureMetalLayer];
   }
   else {[self makeTiles];}
   self.origin = CACurrentMediaTime();
   atomic_init(&_oxidePresentedMutations, 0);
   if (@available(macOS 15.0, *))
   {
      self.displayLink = [self.view displayLinkWithTarget:self selector:@selector(tick:)];
      CGFloat hz = self.window.screen.maximumFramesPerSecond;
      self.displayLink.preferredFrameRateRange = CAFrameRateRangeMake(hz, hz, hz);
      [self.displayLink addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
   }
   else {abort();}
   dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(0.5 * NSEC_PER_SEC)), dispatch_get_main_queue(), ^{
      if (self.hostDisplayTicks == 0 && !self.finished)
      {
         self.timerFallback = YES;
         self.fallbackTimer = [NSTimer scheduledTimerWithTimeInterval:1.0 / 120.0 target:self selector:@selector(fallbackTick:) userInfo:nil repeats:YES];
      }
   });
   dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(self.warmup * NSEC_PER_SEC)), dispatch_get_main_queue(), ^{
      self.warmupComplete = YES;
      atomic_store_explicit(&self->_oxidePresentedMutations, 0, memory_order_relaxed);
      CGFloat hz = self.window.screen.maximumFramesPerSecond;
      self.targetMutations = MAX((NSUInteger)1, (NSUInteger)llround(hz * self.duration));
   });
}
@end

int tile_control_main(void)
{
   @autoreleasepool
   {
      NSApplication *application = NSApplication.sharedApplication;
      application.activationPolicy = NSApplicationActivationPolicyRegular;
      __attribute__((objc_precise_lifetime)) TileControl *control = [[TileControl alloc] init];
      application.delegate = control;
      [application run];
   }
   return 0;
}
