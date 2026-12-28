#import <Foundation/Foundation.h>
#import <Network/Network.h>
#import <stdio.h>

// Capture the real stream callback without opening a socket.
static nw_connection_receive_completion_t pending;
#define nw_connection_receive(connection, minimum, maximum, ...) (pending = (__VA_ARGS__))
#include "../../src/ios/network.m"
#undef nw_connection_receive

@interface TestReceiver : OxideQuicConnection
@end

@implementation TestReceiver
- (void)begin:(BOOL)tcp
{
   self.currentFallback = tcp;
   self.incomingBytes = [NSMutableData new];
   self.receiveBuffer = [NSMutableArray new];
   // The captured callback only compares connection identity.
   _connection = (id)self.incomingBytes;
   [self startReceiveLoop];
}

- (void)signalReceiveOnQueue
{
   // No blocked reader in this test.
}

- (void)closeOnQueue
{
   self.closed = YES;
   _connection = nil;
}
@end

static BOOL checkProgress(BOOL tcp)
{
   TestReceiver *stream = [TestReceiver new];
   [stream begin:tcp];
   const uint8_t frames[32] = {[0] = 16, [16] = 16};
   // Split the header, then join the tail of one frame to the next header.
   const size_t ends[] = {2, 11, 19, 32};
   size_t start = 0;
   for (size_t i = 0; i < sizeof(ends) / sizeof(*ends); ++i)
   {
      size_t end = ends[i];
      nw_connection_receive_completion_t reply = pending;
      pending = nil;
      if (!reply)
      {
         return NO;
      }
      dispatch_data_t first = dispatch_data_create(frames + start, 1, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
      dispatch_data_t rest = dispatch_data_create(frames + start + 1, end - start - 1, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
      reply(dispatch_data_create_concat(first, rest), NULL, false, NULL);
      struct OxideQuicMetrics metrics = {0};
      if (![stream copyMetrics:&metrics] || metrics.total_bytes != end ||
          metrics.payload_bytes != end / 16 * 16 || stream.receiveBuffer.count != end / 16)
      {
         fprintf(stderr, "tcp=%d delivered=%zu total=%llu payload=%llu\n",
                 tcp, end, (unsigned long long)metrics.total_bytes, (unsigned long long)metrics.payload_bytes);
         return NO;
      }
      start = end;
   }
   pending = nil;
   return YES;
}

int main(void)
{
   @autoreleasepool
   {
      __block BOOL passed = NO;
      quic_sync(^{
         passed = checkProgress(NO) && checkProgress(YES);
      });
      if (!passed)
      {
         return 1;
      }
      puts("native receive checks passed");
   }
   return 0;
}
