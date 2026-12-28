#import <Foundation/Foundation.h>
#import <Network/Network.h>
#import <stdio.h>
#import <time.h>

// Deliver the real send callbacks on their serial queue, without opening a socket.
static void (^deliver)(nw_connection_send_completion_t);
static NSMutableArray *callbacks;
static NSUInteger accepted, stopAfter;
static uint64_t simulatedNs;
static size_t byteCount;

static void capturePiece(dispatch_data_t piece, nw_connection_send_completion_t callback)
{
   if (!callbacks)
   {
      deliver(callback);
      return;
   }
   byteCount += dispatch_data_get_size(piece);
   [callbacks addObject:[callback copy]];
}

static long waitForPieces(dispatch_semaphore_t semaphore, dispatch_time_t deadline);
#define clock_gettime_nsec_np(clock) (callbacks ? simulatedNs : clock_gettime_nsec_np(clock))
#define dispatch_time(start, delta) (callbacks ? simulatedNs + (delta) : dispatch_time(start, delta))
#define dispatch_semaphore_wait(sem, deadline) waitForPieces(sem, deadline)
#define nw_connection_send(connection, data, context, complete, callback) capturePiece(data, callback)
#include "../../src/ios/network.m"
#undef nw_connection_send
#undef dispatch_semaphore_wait
#undef dispatch_time
#undef clock_gettime_nsec_np

static long waitForPieces(dispatch_semaphore_t semaphore, dispatch_time_t deadline)
{
   if (!callbacks)
   {
      return dispatch_semaphore_wait(semaphore, deadline);
   }
   // Each accepted piece takes five seconds. A wait can span multiple callbacks.
   while (accepted < stopAfter && accepted < callbacks.count &&
          (accepted + 1) * 5 * NSEC_PER_SEC <= deadline)
   {
      nw_connection_send_completion_t callback = callbacks[accepted++];
      simulatedNs = accepted * 5 * NSEC_PER_SEC;
      quic_sync(^{ callback(NULL); });
      if (accepted == callbacks.count) { return 0; }
   }
   simulatedNs = deadline;
   return 1;
}

@interface TestStream : OxideQuicConnection
@end

@implementation TestStream
- (BOOL)isWritableOnQueue
{
   return !self.closed;
}

- (void)closeOnQueue
{
   self.closed = YES;
}
@end

static BOOL checkSend(NSUInteger pieces, NSUInteger stop, uint64_t limitMs, BOOL success, uint64_t elapsedSeconds)
{
   TestStream *stream = [TestStream new];
   NSMutableData *frame = [NSMutableData dataWithLength:pieces * kOxideSendPieceBytes - 1];
   callbacks = [NSMutableArray array];
   simulatedNs = accepted = byteCount = 0;
   stopAfter = stop;
   BOOL sent = oxide_ios_quic_send((__bridge void *)stream, frame.bytes, frame.length, 15000, limitMs);
   BOOL ok = sent == success && stream.closed == !success &&
             callbacks.count == pieces && byteCount == frame.length &&
             simulatedNs == elapsedSeconds * NSEC_PER_SEC;
   if (!ok)
   {
      fprintf(stderr, "pieces=%lu accepted=%lu sent=%d closed=%d time=%llu ns\n",
              (unsigned long)callbacks.count, (unsigned long)accepted, sent, stream.closed,
              (unsigned long long)simulatedNs);
   }
   callbacks = nil;
   return ok;
}

int main(void)
{
   @autoreleasepool
   {
      uint8_t frame[16 * 1024 + 1] = {0};
      for (int closeFirst = 0; closeFirst <= 1; ++closeFirst)
      {
         TestStream *stream = [TestStream new];
         __block int pieces = 0;
         deliver = ^(nw_connection_send_completion_t callback) {
            ++pieces;
            dispatch_async(quic_queue(), ^{
               if (closeFirst)
               {
                  [stream close];
                  stream.awaitingAnswer = NO;
               }
               callback(NULL);
            });
         };
         BOOL sent = [stream sendBytes:frame length:sizeof(frame) idleTimeout:1000 timeout:2000];
         quic_sync(^{});
         deliver = nil;
         if (pieces != 2 || sent == closeFirst || stream.awaitingAnswer == closeFirst)
         {
            fprintf(stderr, "closed=%d pieces=%d sent=%d awaiting=%d\n",
                    closeFirst, pieces, sent, stream.awaitingAnswer);
            return 1;
         }
      }
      BOOL steady = checkSend(12, 12, 0, YES, 60);
      BOOL stalled = checkSend(12, 6, 0, NO, 45);
      BOOL longSend = checkSend(40, 40, 0, YES, 200);
      BOOL bounded = checkSend(12, 12, 12000, NO, 12);
      if (!steady || !stalled || !longSend || !bounded) { return 1; }
      puts("native send checks passed");
   }
   return 0;
}
