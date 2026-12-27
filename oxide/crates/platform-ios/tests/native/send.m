#import <Foundation/Foundation.h>
#import <Network/Network.h>
#import <stdio.h>

// Deliver the real send callbacks on their serial queue, without opening a socket.
static void (^deliver)(nw_connection_send_completion_t);
#define nw_connection_send(connection, data, context, complete, callback) deliver(callback)
#include "../../src/ios/network.m"
#undef nw_connection_send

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
      puts("native send checks passed");
   }
   return 0;
}
