#import "CoreTimedScroll.h"
#import <XCTest/XCTest.h>

// XCTest runner interfaces used for W3C touch actions by Appium's WebDriverAgent.
// These are used only in the signed test runner on Xcode 27.2.
@protocol TouchPath
- (instancetype)initForTouchAtPoint:(CGPoint)point offset:(NSTimeInterval)time;
- (void)moveToPoint:(CGPoint)point atOffset:(NSTimeInterval)time;
- (void)liftUpAtOffset:(NSTimeInterval)time;
@end

@protocol TouchRecord
- (instancetype)initWithName:(NSString *)name interfaceOrientation:(UIInterfaceOrientation)orientation;
- (void)addPointerEventPath:(id)path;
@end

@protocol TouchSession

- (void)synthesizeEvent:(id)record completion:(void (^)(BOOL, NSError *))completion;
@end

@interface XCUIDevice (CoreTimedScrollSynthesis)
- (id<TouchSession>)eventSynthesizer;
@end

static NSError *failure(NSString *message)
{
   return [NSError errorWithDomain:@"CoreTimedScroll" code:1 userInfo:@{NSLocalizedDescriptionKey: message}];
}

static NSError *submit(id<TouchSession> session, id<TouchRecord> record)
{
   XCTestExpectation *done = [[XCTestExpectation alloc] initWithDescription:@"Completed timed coordinate touches"];
   __block NSError *result = nil;
   [session synthesizeEvent:record completion:^(BOOL success, NSError *error){
      result = error ?: (success ? nil : failure(@"XCTest failed to synthesize the event record"));
      [done fulfill];
   }];
   if ([XCTWaiter waitForExpectations:@[done] timeout:10] != XCTWaiterResultCompleted)
      return failure(@"Timed out submitting the coordinate touches");
   return result;
}

NSError *CoreTimedScroll(CGRect window)
{
   Class pathType = NSClassFromString(@"XCPointerEventPath");
   Class recordType = NSClassFromString(@"XCSynthesizedEventRecord");
   if (![pathType instancesRespondToSelector:@selector(initForTouchAtPoint:offset:)] ||
       ![pathType instancesRespondToSelector:@selector(moveToPoint:atOffset:)] ||
       ![pathType instancesRespondToSelector:@selector(liftUpAtOffset:)] ||
       ![recordType instancesRespondToSelector:@selector(initWithName:interfaceOrientation:)] ||
       ![recordType instancesRespondToSelector:@selector(addPointerEventPath:)] ||
       ![XCUIDevice.sharedDevice respondsToSelector:@selector(eventSynthesizer)])
      return failure(@"Installed XCTest lacks timed event synthesis");
   id<TouchSession> session = [XCUIDevice.sharedDevice eventSynthesizer];
   if (![(id)session respondsToSelector:@selector(synthesizeEvent:completion:)])
      return failure(@"Installed XCTest session lacks timed event submission");
   if (CGRectIsEmpty(window) || CGRectGetWidth(window) >= CGRectGetHeight(window))
      return failure(@"Expected the benchmark's portrait window");
   CGPoint (^point)(CGFloat) = ^(CGFloat y) {
      return CGPointMake(CGRectGetMidX(window), CGRectGetMinY(window) + CGRectGetHeight(window) * y);
   };
   id<TouchRecord> record = [(id<TouchRecord>)[recordType alloc] initWithName:@"Scroll interruption" interfaceOrientation:UIInterfaceOrientationPortrait];
   id<TouchPath> up = [(id<TouchPath>)[pathType alloc] initForTouchAtPoint:point(0.74) offset:0];
   [up moveToPoint:point(0.30) atOffset:0.220];
   [up liftUpAtOffset:0.223];
   [record addPointerEventPath:up];
   NSError *forwardError = submit(session, record);
   if (forwardError) return forwardError;
   // The OS collapses the no-touch section between two paths in one event record.
   // Wait after the first completed physical lift without querying the scrolling app.
   [NSThread sleepForTimeInterval:0.050];
   record = [(id<TouchRecord>)[recordType alloc] initWithName:@"Reverse while gliding" interfaceOrientation:UIInterfaceOrientationPortrait];
   id<TouchPath> down = [(id<TouchPath>)[pathType alloc] initForTouchAtPoint:point(0.28) offset:0];
   [down moveToPoint:point(0.66) atOffset:0.270];
   [down moveToPoint:point(0.72) atOffset:0.400];
   [down liftUpAtOffset:0.403];
   [record addPointerEventPath:down];
   return submit(session, record);
}
