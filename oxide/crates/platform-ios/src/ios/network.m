#import <Foundation/Foundation.h>
#import <Network/Network.h>
#import <Security/Security.h>
#import <Security/SecProtocolMetadata.h>
#import <Security/SecProtocolOptions.h>
#import <Security/SecProtocolTypes.h>
#import <dispatch/dispatch.h>
#import <limits.h>
#import <math.h>
#import <stdbool.h>
#import <stdint.h>
#import <string.h>
#import <time.h>

#import "network.h"

static const size_t kOxideMaxFrameBytes = 16 * 1024 * 1024;
static const NSUInteger kOxideMaxQueuedReceiveFrames = 64;
static const NSUInteger kOxideMaxQueuedReceiveBytes = 32 * 1024 * 1024;
static char kOxideQuicQueueContext;
static void (*g_oxide_reachability_callback)(uint32_t status, uint32_t iface,
                                             uint8_t expensive) = NULL;
static id g_oxide_reachability_monitor = nil;

enum OxideSendOutcome
{
   OxideSendOutcomePending = 0,
   OxideSendOutcomeSucceeded = 1,
   OxideSendOutcomeFailed = 2,
   OxideSendOutcomeTimedOut = 3,
};

static dispatch_queue_t quic_queue(void)
{
   static dispatch_queue_t queue;
   static dispatch_once_t once;
   dispatch_once(&once, ^{
      queue =
          dispatch_queue_create("com.oxide.platform.network.quic",
                                DISPATCH_QUEUE_SERIAL);
      dispatch_queue_set_specific(queue, &kOxideQuicQueueContext,
                                  &kOxideQuicQueueContext, NULL);
   });
   return queue;
}

static void quic_sync(dispatch_block_t block)
{
   // Session fields are queue-confined; callbacks execute inline to avoid a
   // recursive dispatch_sync deadlock.
   if (dispatch_get_specific(&kOxideQuicQueueContext) ==
       &kOxideQuicQueueContext)
   {
      block();
      return;
   }
   dispatch_sync(quic_queue(), block);
}

static BOOL env_truthy(const char *name)
{
   const char *value = getenv(name);
   if (value == NULL)
   {
      return NO;
   }
   return strcasecmp(value, "1") == 0 || strcasecmp(value, "true") == 0 ||
          strcasecmp(value, "yes") == 0 || strcasecmp(value, "on") == 0;
}

static BOOL network_debug_enabled(void)
{
   return env_truthy("OXIDE_NETWORK_DEBUG_LOG");
}

static uint64_t monotonic_deadline_after_ms(uint64_t timeoutMs)
{
   uint64_t nowNs = clock_gettime_nsec_np(CLOCK_MONOTONIC);
   if (timeoutMs > (UINT64_MAX - nowNs) / NSEC_PER_MSEC)
   {
      return UINT64_MAX;
   }
   return nowNs + timeoutMs * NSEC_PER_MSEC;
}

static uint64_t monotonic_remaining_ns(uint64_t deadlineNs)
{
   uint64_t nowNs = clock_gettime_nsec_np(CLOCK_MONOTONIC);
   return deadlineNs > nowNs ? deadlineNs - nowNs : 0;
}

static dispatch_time_t dispatch_deadline_for_remaining(uint64_t remainingNs)
{
   int64_t deltaNs = remainingNs > INT64_MAX ? INT64_MAX
                                              : (int64_t)remainingNs;
   return dispatch_time(DISPATCH_TIME_NOW, deltaNs);
}

// QUIC gets this long alone before TCP starts next to it. Both then run, and the
// first one ready carries the connection, so a network that drops UDP costs the
// head start and not a timeout.
static const uint64_t kOxideQuicHeadStartMs = 250;
// Where QUIC worked before, silence is more likely a slow answer than a block.
static const uint64_t kOxideQuicMaxHeadStartMs = 1000;
// Where TCP won last time both start almost together. QUIC is still tried and
// still wins if it works, because it needs one round trip less.
static const uint64_t kOxideQuicShortHeadStartMs = 50;
static const NSUInteger kOxideMaxKnownNetworks = 32;
// A QUIC connection that moved to another network and then answers nothing for
// this long is dropped, since the new network may block UDP.
static const uint64_t kOxideMovedSilenceMs = 1000;
// While on TCP, QUIC is tried again in the background after this long, then
// after twice as long each time.
static const uint64_t kOxideQuicProbeDelayMs = 30000;
static const uint64_t kOxideMaxQuicProbeDelayMs = 600000;
static const uint64_t kOxideQuicProbeTimeoutMs = 5000;
// TCP is only given up for QUIC after this long without traffic.
static const uint64_t kOxideIdleBeforeMoveMs = 3000;
// The server answers or gives up within 30 s. A request open for longer than
// this no longer holds the connection.
static const uint64_t kOxideUnansweredBeforeMoveMs = 35000;
static const NSUInteger kOxideOpenRequestsBeforeSweep = 256;
// A frame of this size is an acknowledgement and gets no answer. It is also the
// size of the header, whose last eight bytes hold the message ID.
static const size_t kOxideAckFrameBytes = 16;
// Network.framework reports a send once it has taken all of its bytes. A long
// frame goes out in pieces of this size, so that a slow line shows progress.
static const size_t kOxideSendPieceBytes = 16 * 1024;

static NSNumber *frame_message_id(const uint8_t *frame)
{
   uint64_t messageID = 0;
   memcpy(&messageID, frame + 8, sizeof(messageID));
   return @(messageID);
}

// Names the network by its interface and routers. A clash between two networks
// only changes how soon TCP starts.
static NSString *network_name(nw_path_t path)
{
   if (path == NULL)
   {
      return nil;
   }
   NSMutableString *name = [NSMutableString string];
   nw_path_enumerate_interfaces(path, ^bool(nw_interface_t interface) {
      [name appendFormat:@"%s", nw_interface_get_name(interface)];
      return false;
   });
   nw_path_enumerate_gateways(path, ^bool(nw_endpoint_t gateway) {
      if (nw_endpoint_get_type(gateway) == nw_endpoint_type_address)
      {
         char *address = nw_endpoint_copy_address_string(gateway);
         if (address != NULL)
         {
            [name appendFormat:@" %s", address];
            free(address);
         }
      }
      return true;
   });
   return name.length > 0 ? name : nil;
}

// The time QUIC last took to connect on each network, or 0 where TCP won.
static NSMutableDictionary<NSString *, NSNumber *> *quic_connect_times(void)
{
   static NSMutableDictionary<NSString *, NSNumber *> *times;
   static dispatch_once_t once;
   dispatch_once(&once, ^{
      times = [NSMutableDictionary dictionary];
   });
   return times;
}

static void remember_quic_connect_time(nw_connection_t connection,
                                       uint64_t elapsedMs)
{
   NSString *name =
       network_name(nw_connection_copy_current_path(connection));
   if (name == nil)
   {
      return;
   }
   NSMutableDictionary<NSString *, NSNumber *> *times = quic_connect_times();
   @synchronized(times)
   {
      if (times[name] == nil && times.count >= kOxideMaxKnownNetworks)
      {
         [times removeAllObjects];
      }
      times[name] = @(elapsedMs);
   }
}

// Shared by all connections, so a network where QUIC keeps failing after it
// connects is not tried ever more often.
static uint64_t next_quic_probe_delay_ms(BOOL quicConnected)
{
   static uint64_t delayMs = 0;
   NSMutableDictionary<NSString *, NSNumber *> *times = quic_connect_times();
   @synchronized(times)
   {
      uint64_t current = MAX(delayMs, kOxideQuicProbeDelayMs);
      delayMs = quicConnected ? 0 : MIN(kOxideMaxQuicProbeDelayMs, current * 2);
      return current;
   }
}

static uint64_t quic_head_start_ms(nw_connection_t connection)
{
   NSString *name =
       network_name(nw_connection_copy_current_path(connection));
   NSNumber *known = nil;
   if (name != nil)
   {
      NSMutableDictionary<NSString *, NSNumber *> *times = quic_connect_times();
      @synchronized(times)
      {
         known = times[name];
      }
   }
   if (known == nil)
   {
      return kOxideQuicHeadStartMs;
   }
   uint64_t elapsedMs = known.unsignedLongLongValue;
   if (elapsedMs == 0)
   {
      return kOxideQuicShortHeadStartMs;
   }
   return MIN(kOxideQuicMaxHeadStartMs,
              MAX(kOxideQuicHeadStartMs, elapsedMs * 2));
}

static NSString *network_transport_name(BOOL fallback)
{
   return fallback ? @"tcp_tls" : @"quic";
}

static NSString *network_state_name(nw_connection_state_t state)
{
   switch (state)
   {
   case nw_connection_state_invalid:
      return @"invalid";
   case nw_connection_state_waiting:
      return @"waiting";
   case nw_connection_state_preparing:
      return @"preparing";
   case nw_connection_state_ready:
      return @"ready";
   case nw_connection_state_failed:
      return @"failed";
   case nw_connection_state_cancelled:
      return @"cancelled";
   default:
      return @"unknown";
   }
}

static uint8_t path_kind_for_path(nw_path_t path)
{
   __block uint8_t kind = 3; // Unknown
   if (path == NULL)
   {
      return kind;
   }

   nw_path_enumerate_interfaces(path, ^bool(nw_interface_t interface) {
     if (interface == NULL)
     {
        return true;
     }
     nw_interface_type_t type = nw_interface_get_type(interface);
     if (type == nw_interface_type_wifi)
     {
        kind = 0;
        return false;
     }
     if (type == nw_interface_type_cellular)
     {
        kind = 1;
        return false;
     }
     if (type == nw_interface_type_wired)
     {
        kind = 2;
        return false;
     }
     return true;
   });
   return kind;
}

static NSArray *copy_trust_anchors(const struct OxideQuicTlsConfig *tls)
{
   if (tls == NULL || tls->trust_anchors == NULL ||
       tls->trust_anchor_count == 0)
   {
      return nil;
   }
   NSMutableArray *anchors =
       [[NSMutableArray alloc] initWithCapacity:tls->trust_anchor_count];
   for (size_t index = 0; index < tls->trust_anchor_count; index++)
   {
      const struct OxideTlsTrustAnchor anchor = tls->trust_anchors[index];
      if (anchor.data == NULL || anchor.len == 0 ||
          anchor.len > (size_t)LONG_MAX)
      {
         return nil;
      }
      CFDataRef data =
          CFDataCreate(kCFAllocatorDefault, anchor.data, (CFIndex)anchor.len);
      if (data == NULL)
      {
         return nil;
      }
      SecCertificateRef certificate =
          SecCertificateCreateWithData(kCFAllocatorDefault, data);
      CFRelease(data);
      if (certificate == NULL)
      {
         return nil;
      }
      CFDataRef canonical = SecCertificateCopyData(certificate);
      BOOL exact = canonical != NULL &&
                   (size_t)CFDataGetLength(canonical) == anchor.len &&
                   memcmp(CFDataGetBytePtr(canonical), anchor.data,
                          anchor.len) == 0;
      if (canonical != NULL)
      {
         CFRelease(canonical);
      }
      if (!exact)
      {
         CFRelease(certificate);
         return nil;
      }
      [anchors addObject:(__bridge_transfer id)certificate];
   }
   return anchors;
}

static BOOL evaluate_sec_trust(SecTrustRef trust, NSArray *anchors,
                               size_t configured_anchor_count,
                               BOOL enforce_hostname)
{
   if (trust == NULL ||
       configured_anchor_count != (size_t)anchors.count)
   {
      return NO;
   }

   OSStatus status = errSecSuccess;
   if (!enforce_hostname)
   {
      // Hostname suppression changes only identity matching; TLS server usage
      // and the certificate chain remain mandatory.
      SecPolicyRef policy = SecPolicyCreateSSL(true, NULL);
      if (policy == NULL)
      {
         return NO;
      }
      status = SecTrustSetPolicies(trust, policy);
      CFRelease(policy);
   }

   if (status == errSecSuccess && configured_anchor_count > 0)
   {
      CFArrayRef anchor_array = (__bridge CFArrayRef)anchors;
      status = SecTrustSetAnchorCertificates(trust, anchor_array);
      if (status == errSecSuccess)
      {
         status = SecTrustSetAnchorCertificatesOnly(trust, true);
      }
   }

   return status == errSecSuccess && SecTrustEvaluateWithError(trust, NULL);
}

static BOOL evaluate_peer_trust(sec_trust_t trust_ref, NSArray *anchors,
                                size_t configured_anchor_count,
                                BOOL enforce_hostname)
{
   if (trust_ref == NULL)
   {
      return NO;
   }
   SecTrustRef trust = sec_trust_copy_ref(trust_ref);
   if (trust == NULL)
   {
      return NO;
   }
   BOOL ok = evaluate_sec_trust(trust, anchors, configured_anchor_count,
                                enforce_hostname);
   CFRelease(trust);
   return ok;
}

static SecIdentityRef copy_identity(const struct OxideQuicTlsConfig *tls)
{
   if (tls == NULL || tls->identity_der == NULL || tls->identity_der_len == 0
       || tls->private_key_pkcs8 == NULL ||
       tls->private_key_pkcs8_len == 0)
   {
      return NULL;
   }

   CFDataRef cert_data =
       CFDataCreate(NULL, tls->identity_der, (CFIndex)tls->identity_der_len);
   if (cert_data == NULL)
   {
      return NULL;
   }
   SecCertificateRef certificate = SecCertificateCreateWithData(NULL, cert_data);
   CFRelease(cert_data);
   if (certificate == NULL)
   {
      return NULL;
   }

   CFDataRef key_data = CFDataCreate(NULL, tls->private_key_pkcs8,
                                     (CFIndex)tls->private_key_pkcs8_len);
   if (key_data == NULL)
   {
      CFRelease(certificate);
      return NULL;
   }

   CFDictionaryRef attributes = (__bridge CFDictionaryRef)@{
      (__bridge NSString *)kSecAttrKeyType :
          (__bridge NSString *)kSecAttrKeyTypeRSA,
      (__bridge NSString *)kSecAttrKeyClass :
          (__bridge NSString *)kSecAttrKeyClassPrivate,
      (__bridge NSString *)kSecAttrKeySizeInBits : @(2048),
   };
   SecKeyRef private_key = SecKeyCreateWithData(key_data, attributes, NULL);
   CFRelease(key_data);
   if (private_key == NULL)
   {
      CFRelease(certificate);
      return NULL;
   }

   SecIdentityRef identity =
       SecIdentityCreate(NULL, certificate, private_key);
   CFRelease(certificate);
   CFRelease(private_key);
   return identity;
}

static void configure_sec_options(sec_protocol_options_t sec_options,
                                  const struct OxideQuicTlsConfig *tls,
                                  const char *server_name,
                                  NSString *alpn,
                                  BOOL tls13Only)
{
   if (sec_options == NULL)
   {
      return;
   }

   if (server_name != NULL && server_name[0] != '\0')
   {
      sec_protocol_options_set_tls_server_name(sec_options, server_name);
   }

   if (alpn != nil && alpn.length > 0)
   {
      sec_protocol_options_add_tls_application_protocol(sec_options, alpn.UTF8String);
   }

   sec_protocol_options_set_tls_tickets_enabled(sec_options, true);
   sec_protocol_options_set_tls_resumption_enabled(sec_options, true);
   if (tls13Only)
   {
      sec_protocol_options_set_min_tls_protocol_version(
          sec_options, tls_protocol_version_TLSv13);
      sec_protocol_options_set_max_tls_protocol_version(
          sec_options, tls_protocol_version_TLSv13);
   }

   SecIdentityRef identity_ref = copy_identity(tls);
   if (identity_ref != NULL)
   {
      sec_identity_t identity = sec_identity_create(identity_ref);
      CFRelease(identity_ref);
      if (identity != NULL)
      {
         sec_protocol_options_set_local_identity(sec_options, identity);
      }
   }

   const BOOL enforce_hostname = tls == NULL || tls->enforce_hostname;
   const size_t configured_anchor_count =
       tls == NULL ? 0 : tls->trust_anchor_count;
   NSArray *anchors = copy_trust_anchors(tls);
   if (!enforce_hostname || configured_anchor_count > 0)
   {
      NSArray *anchors_copy = [anchors copy];
      sec_protocol_options_set_verify_block(
          sec_options,
          ^(sec_protocol_metadata_t metadata, sec_trust_t trust_ref,
            sec_protocol_verify_complete_t complete) {
            (void)metadata;
            complete(evaluate_peer_trust(trust_ref, anchors_copy,
                                         configured_anchor_count,
                                         enforce_hostname));
          },
          dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0));
   }
}

@interface OxideQuicConnection : NSObject
{
   nw_connection_t _connection;
   // TCP racing a QUIC attempt that has not answered yet.
   nw_connection_t _rival;
   // QUIC tried again in the background while TCP carries the traffic.
   nw_connection_t _probe;
   nw_parameters_t _quicParameters;
   nw_parameters_t _tlsParameters;
   OxideQuicReceiveWaker _receiveWaker;
   void *_receiveWakerContext;
}

@property(nonatomic, strong, readonly) dispatch_queue_t queue;
@property(nonatomic, assign) struct OxideQuicConfig quicConfig;
@property(nonatomic, assign) struct OxideQuicRetryPolicy retryPolicy;
@property(nonatomic, assign) struct OxideQuicMetrics metrics;
@property(nonatomic, assign) BOOL fallbackUsed;
@property(nonatomic, assign) BOOL ready;
@property(nonatomic, assign) nw_connection_state_t state;
@property(nonatomic, strong, readonly) dispatch_semaphore_t readySignal;
@property(nonatomic, strong, readonly) dispatch_semaphore_t receiveSignal;
@property(nonatomic, assign) NSUInteger attempt;
// A QUIC try and the TCP try next to it are one round.
@property(nonatomic, assign) NSUInteger failedRounds;
@property(nonatomic, assign) BOOL closed;
@property(nonatomic, assign) BOOL currentFallback;
@property(nonatomic, assign) NSUInteger fallbackTimer;
@property(nonatomic, copy) NSString *networkName;
@property(nonatomic, assign) BOOL movedNetwork;
@property(nonatomic, assign) BOOL checkingMove;
@property(nonatomic, assign) BOOL awaitingAnswer;
// On TCP, when each request without an answer was sent, by message ID.
@property(nonatomic, strong)
    NSMutableDictionary<NSNumber *, NSNumber *> *openRequests;
@property(nonatomic, assign) NSUInteger receiveCount;
@property(nonatomic, assign) uint64_t lastTrafficNs;
@property(nonatomic, copy) NSString *host;
@property(nonatomic, assign) uint16_t port;
@property(nonatomic, strong) NSDate *handshakeStart;
@property(nonatomic, strong) NSMutableArray<NSData *> *receiveBuffer;
@property(nonatomic, assign) NSUInteger queuedReceiveBytes;
@property(nonatomic, strong) NSMutableData *incomingBytes;

- (instancetype)initWithEndpoint:(NSString *)endpoint
                            port:(uint16_t)port
                             cfg:(const struct OxideQuicConfig *)cfg
                           retry:(const struct OxideQuicRetryPolicy *)retry
                             tls:(const struct OxideQuicTlsConfig *)tls;
- (void)start;
- (void)close;
- (BOOL)copyMetrics:(struct OxideQuicMetrics *)outMetrics;

@end

@interface OxideQuicConnection ()

- (void)startAttemptWithParameters:(nw_parameters_t)parameters
                          fallback:(BOOL)fallback;
- (void)handleReady;
- (void)handleFailure:(nw_error_t)error
              fallback:(BOOL)attemptedFallback
              terminal:(BOOL)terminalEvent;
- (void)scheduleRetryWithParameters:(nw_parameters_t)parameters
                            fallback:(BOOL)fallback;
- (nw_connection_t)openConnectionWithParameters:(nw_parameters_t)parameters
                                       fallback:(BOOL)fallback;
- (BOOL)hasNoNetwork;
- (void)armTcpRivalAfter:(uint64_t)delayMs;
- (void)startTcpRival;
- (void)promoteTcpRival;
- (void)tcpRivalChangedState:(nw_connection_state_t)state;
- (uint64_t)retryDelayMs;
- (BOOL)hasOpenRequest;
- (void)noteSentFrame:(const uint8_t *)frame length:(size_t)len;
- (void)networkChangedTo:(NSString *)name;
- (void)checkMovedConnection;
- (void)cancelProbe;
- (void)scheduleQuicProbe;
- (void)startQuicProbe;
- (void)quicProbeChangedState:(nw_connection_state_t)state;
- (void)moveToQuicWhenIdle;
- (void)setKeepaliveInterval:(uint16_t)seconds;
- (void)configureReadyKeepalive;
- (void)startReceiveLoop;
- (void)drainIncomingBytes;
- (BOOL)waitForReady:(uint64_t)timeoutMs;
- (BOOL)isWritableOnQueue;
- (BOOL)waitForWritableConnection:(uint64_t)deadlineNs;
- (BOOL)sendBytes:(const uint8_t *)data
            length:(size_t)len
       idleTimeout:(uint64_t)idleTimeoutMs
           timeout:(uint64_t)timeoutMs;
- (NSData *)popReceived:(uint64_t)timeoutMs;
- (void)setReceiveWaker:(OxideQuicReceiveWaker)wake context:(void *)context;
- (void)signalReceiveOnQueue;
- (void)closeOnQueue;
- (BOOL)copyClosedState;

@end

@implementation OxideQuicConnection

- (instancetype)initWithEndpoint:(NSString *)endpoint
                            port:(uint16_t)port
                             cfg:(const struct OxideQuicConfig *)cfg
                           retry:(const struct OxideQuicRetryPolicy *)retry
                             tls:(const struct OxideQuicTlsConfig *)tls
{
   self = [super init];
   if (!self)
   {
      return nil;
   }
   _queue = quic_queue();
   _host = [endpoint copy];
   _port = port;
   _quicConfig = *cfg;
   _retryPolicy = *retry;
   NSString *alpn = nil;
   if (cfg->alpn != NULL && cfg->alpn[0] != '\0')
   {
      alpn = [NSString stringWithUTF8String:cfg->alpn];
   }
   uint32_t idleTimeoutMs = _quicConfig.idle_timeout_ms;
   uint16_t maxUdpPayloadSize = _quicConfig.max_datagram_size;
   // TCP keepalive is fixed before connecting, including for later fallback attempts.
   uint16_t keepaliveIntervalSecs = _quicConfig.keepalive_interval_secs;
   _metrics = (struct OxideQuicMetrics){0};
   _receiveBuffer = [[NSMutableArray alloc] init];
   _queuedReceiveBytes = 0;
   _incomingBytes = [[NSMutableData alloc] init];
   _openRequests = [[NSMutableDictionary alloc] init];
   _ready = NO;
   _state = nw_connection_state_invalid;
   _readySignal = dispatch_semaphore_create(0);
   _receiveSignal = dispatch_semaphore_create(0);

   _quicParameters = nw_parameters_create_quic(^(
       nw_protocol_options_t quic_options) {
     sec_protocol_options_t sec_options =
         nw_quic_copy_sec_protocol_options(quic_options);
     configure_sec_options(sec_options, tls, endpoint.UTF8String, alpn, NO);
     nw_quic_set_idle_timeout(quic_options, idleTimeoutMs);
     nw_quic_set_max_udp_payload_size(quic_options, maxUdpPayloadSize);
   });
   if (_quicParameters == NULL)
   {
      return nil;
   }
   nw_parameters_set_prefer_no_proxy(_quicParameters, true);
   nw_parameters_set_reuse_local_address(_quicParameters, true);

   _tlsParameters = nw_parameters_create_secure_tcp(^(
     nw_protocol_options_t tls_options) {
     sec_protocol_options_t sec_options =
         nw_tls_copy_sec_protocol_options(tls_options);
     configure_sec_options(sec_options, tls, endpoint.UTF8String, alpn, YES);
   }, ^(nw_protocol_options_t tcp_options) {
     nw_tcp_options_set_enable_fast_open(tcp_options, true);
     if (keepaliveIntervalSecs > 0)
     {
        nw_tcp_options_set_enable_keepalive(tcp_options, true);
        nw_tcp_options_set_keepalive_idle_time(tcp_options, keepaliveIntervalSecs);
        nw_tcp_options_set_keepalive_interval(tcp_options, keepaliveIntervalSecs);
     }
   });
   if (_tlsParameters != NULL)
   {
      nw_parameters_set_prefer_no_proxy(_tlsParameters, true);
      nw_parameters_set_reuse_local_address(_tlsParameters, true);
      nw_parameters_set_fast_open_enabled(_tlsParameters, true);
   }

   return self;
}

- (void)dealloc
{
   [self close];
   _quicParameters = NULL;
   _tlsParameters = NULL;
}

- (void)start
{
   quic_sync(^{
     if (self.closed)
     {
        return;
     }
     if (self.quicConfig.force_tcp_tls && self->_tlsParameters != NULL)
     {
        [self startAttemptWithParameters:self->_tlsParameters fallback:YES];
        return;
     }
     [self startAttemptWithParameters:self->_quicParameters fallback:NO];
   });
}

- (void)startAttemptWithParameters:(nw_parameters_t)parameters
                          fallback:(BOOL)fallback
{
   if (parameters == NULL || self.closed)
   {
      return;
   }

   self.ready = NO;
   [self.receiveBuffer removeAllObjects];
   self.queuedReceiveBytes = 0;
   [self.incomingBytes setLength:0];
   [self.openRequests removeAllObjects];

   self.handshakeStart = [NSDate date];
   self.attempt += 1;
   self.fallbackTimer += 1;
   _metrics.attempts = (uint32_t)self.attempt;
   if (fallback)
   {
      self.fallbackUsed = YES;
      _metrics.fallback_used = true;
   }

   if (_connection != NULL)
   {
      nw_connection_cancel(_connection);
      _connection = NULL;
   }
   if (_rival != NULL)
   {
      nw_connection_cancel(_rival);
      _rival = NULL;
   }
   [self cancelProbe];
   self.currentFallback = fallback;
   _connection = [self openConnectionWithParameters:parameters fallback:fallback];
   self.state = _connection == NULL ? nw_connection_state_invalid
                                    : nw_connection_state_preparing;
}

- (nw_connection_t)openConnectionWithParameters:(nw_parameters_t)parameters
                                       fallback:(BOOL)fallback
{
   const char *hostCString = self.host.UTF8String;
   char portCString[8] = {0};
   snprintf(portCString, sizeof(portCString), "%u", self.port);
   nw_endpoint_t endpoint = nw_endpoint_create_host(hostCString, portCString);
   if (endpoint == NULL)
   {
      return NULL;
   }

   nw_connection_t connection = nw_connection_create(endpoint, parameters);
   if (connection == NULL)
   {
      return NULL;
   }
   nw_connection_set_queue(connection, self.queue);
   NSUInteger attemptNumber = self.attempt;
   if (network_debug_enabled())
   {
      NSLog(@"Oxide network connect attempt transport=%@ endpoint=%@:%u "
            @"attempt=%lu",
            network_transport_name(fallback), self.host, self.port,
            (unsigned long)attemptNumber);
   }

   __weak typeof(self) weakSelf = self;
   nw_connection_set_state_changed_handler(
       connection, ^(nw_connection_state_t state, nw_error_t error) {
         __strong typeof(self) strongSelf = weakSelf;
         if (!strongSelf)
         {
            return;
         }
         if (strongSelf->_connection != connection &&
             strongSelf->_rival != connection &&
             strongSelf->_probe != connection)
         {
            return;
         }
         if (network_debug_enabled())
         {
            NSLog(@"Oxide network state transport=%@ endpoint=%@:%u "
                  @"attempt=%lu state=%@ error=%@",
                  network_transport_name(fallback), strongSelf.host,
                  strongSelf.port, (unsigned long)attemptNumber,
                  network_state_name(state), error);
         }
         if (strongSelf->_probe == connection)
         {
            [strongSelf quicProbeChangedState:state];
            return;
         }
         if (strongSelf->_rival == connection)
         {
            [strongSelf tcpRivalChangedState:state];
            return;
         }
         strongSelf.state = state;
         switch (state)
         {
         case nw_connection_state_ready:
            [strongSelf handleReady];
            break;
         case nw_connection_state_invalid:
         case nw_connection_state_failed:
         case nw_connection_state_cancelled:
            [strongSelf handleFailure:error
                              fallback:fallback
                              terminal:YES];
            break;
         case nw_connection_state_preparing:
            [strongSelf armTcpRivalAfter:quic_head_start_ms(connection)];
            break;
         case nw_connection_state_waiting:
            [strongSelf handleFailure:error
                              fallback:fallback
                              terminal:NO];
            break;
         default:
            break;
         }
       });

   nw_connection_set_path_changed_handler(connection, ^(nw_path_t path) {
      __strong typeof(self) strongSelf = weakSelf;
      if (strongSelf && strongSelf->_connection == connection &&
          strongSelf.ready)
      {
         [strongSelf networkChangedTo:network_name(path)];
      }
   });
   nw_connection_start(connection);
   return connection;
}

- (BOOL)hasNoNetwork
{
   nw_path_t path = nw_connection_copy_current_path(_connection);
   return path != NULL && nw_path_get_status(path) == nw_path_status_unsatisfied;
}

- (void)armTcpRivalAfter:(uint64_t)delayMs
{
   self.fallbackTimer += 1;
   if (self.currentFallback || !self.quicConfig.allow_fallback ||
       _tlsParameters == NULL || _connection == NULL || _rival != NULL ||
       self.ready || self.closed)
   {
      return;
   }

   NSUInteger expectedTimer = self.fallbackTimer;
   __weak typeof(self) weakSelf = self;
   dispatch_after(
       dispatch_time(DISPATCH_TIME_NOW, (int64_t)(delayMs * NSEC_PER_MSEC)),
       self.queue, ^{
         __strong typeof(self) strongSelf = weakSelf;
         if (!strongSelf || strongSelf.closed || strongSelf.ready ||
             strongSelf.fallbackTimer != expectedTimer)
         {
            return;
         }
         [strongSelf startTcpRival];
       });
}

- (void)startTcpRival
{
   // Without a network QUIC goes back to preparing once there is one, which
   // arms this again.
   if (_connection == NULL || _rival != NULL || [self hasNoNetwork])
   {
      return;
   }
   self.attempt += 1;
   _metrics.attempts = (uint32_t)self.attempt;
   _rival = [self openConnectionWithParameters:_tlsParameters fallback:YES];
}

- (void)promoteTcpRival
{
   nw_connection_cancel(_connection);
   _connection = _rival;
   _rival = NULL;
   self.fallbackTimer += 1;
   self.currentFallback = YES;
   self.fallbackUsed = YES;
   _metrics.fallback_used = true;
}

- (void)tcpRivalChangedState:(nw_connection_state_t)state
{
   switch (state)
   {
   case nw_connection_state_ready:
      remember_quic_connect_time(_rival, 0);
      [self promoteTcpRival];
      self.state = state;
      [self handleReady];
      break;
   case nw_connection_state_invalid:
   case nw_connection_state_waiting:
   case nw_connection_state_failed:
   case nw_connection_state_cancelled:
      // QUIC is still trying, so only TCP starts over.
      nw_connection_cancel(_rival);
      _rival = NULL;
      self.failedRounds += 1;
      if (self.failedRounds < self.retryPolicy.max_attempts)
      {
         [self armTcpRivalAfter:[self retryDelayMs]];
      }
      break;
   default:
      break;
   }
}

- (void)handleReady
{
   if (self.closed)
   {
      return;
   }

   NSTimeInterval elapsed =
       [[NSDate date] timeIntervalSinceDate:self.handshakeStart];
   _metrics.handshake_ms = (uint64_t)(elapsed * 1000.0);
   _metrics.resume_ms = 0;
   self.ready = YES;
   if (_rival != NULL)
   {
      nw_connection_cancel(_rival);
      _rival = NULL;
   }
   self.fallbackUsed = self.currentFallback;
   _metrics.fallback_used = self.currentFallback;
   self.networkName =
       network_name(nw_connection_copy_current_path(_connection));
   self.lastTrafficNs = clock_gettime_nsec_np(CLOCK_MONOTONIC);
   if (!self.currentFallback)
   {
      remember_quic_connect_time(_connection, MAX(_metrics.handshake_ms, 1));
   }
   dispatch_semaphore_signal(self.readySignal);
   [self configureReadyKeepalive];
   [self startReceiveLoop];
   if (self.currentFallback)
   {
      [self scheduleQuicProbe];
   }
   else
   {
      next_quic_probe_delay_ms(YES);
   }
}

- (void)noteSentFrame:(const uint8_t *)frame length:(size_t)len
{
   self.lastTrafficNs = clock_gettime_nsec_np(CLOCK_MONOTONIC);
   if (len > kOxideAckFrameBytes)
   {
      if (self.currentFallback)
      {
         if (self.openRequests.count >= kOxideOpenRequestsBeforeSweep)
         {
            [self hasOpenRequest];
         }
         self.openRequests[frame_message_id(frame)] = @(self.lastTrafficNs);
      }
      self.awaitingAnswer = YES;
      [self checkMovedConnection];
   }
}

- (void)networkChangedTo:(NSString *)name
{
   if (name == nil || [name isEqualToString:self.networkName])
   {
      return;
   }
   self.networkName = name;
   self.movedNetwork = YES;
   [self checkMovedConnection];
}

- (void)checkMovedConnection
{
   if (!self.movedNetwork || !self.awaitingAnswer || self.checkingMove ||
       self.currentFallback)
   {
      return;
   }
   self.checkingMove = YES;
   NSUInteger expectedCount = self.receiveCount;
   NSString *name = self.networkName;
   __weak typeof(self) weakSelf = self;
   dispatch_after(
       dispatch_time(DISPATCH_TIME_NOW,
                     (int64_t)(kOxideMovedSilenceMs * NSEC_PER_MSEC)),
       self.queue, ^{
         __strong typeof(self) strongSelf = weakSelf;
         if (!strongSelf || !strongSelf.ready)
         {
            return;
         }
         strongSelf.checkingMove = NO;
         if (![name isEqualToString:strongSelf.networkName])
         {
            [strongSelf checkMovedConnection];
            return;
         }
         if (strongSelf.receiveCount != expectedCount)
         {
            strongSelf.movedNetwork = NO;
            return;
         }
         [strongSelf closeOnQueue];
       });
}

- (void)cancelProbe
{
   if (_probe != NULL)
   {
      nw_connection_cancel(_probe);
      _probe = NULL;
   }
}

- (void)scheduleQuicProbe
{
   if (!self.currentFallback || !self.quicConfig.allow_fallback ||
       self.quicConfig.force_tcp_tls)
   {
      return;
   }
   nw_connection_t connection = _connection;
   __weak typeof(self) weakSelf = self;
   dispatch_after(
       dispatch_time(DISPATCH_TIME_NOW, (int64_t)(next_quic_probe_delay_ms(NO) *
                                                  NSEC_PER_MSEC)),
       self.queue, ^{
         __strong typeof(self) strongSelf = weakSelf;
         if (strongSelf && strongSelf.ready &&
             strongSelf->_connection == connection)
         {
            [strongSelf startQuicProbe];
         }
       });
}

- (void)startQuicProbe
{
   _probe = [self openConnectionWithParameters:_quicParameters fallback:NO];
   nw_connection_t probe = _probe;
   if (probe == NULL)
   {
      return;
   }
   __weak typeof(self) weakSelf = self;
   dispatch_after(
       dispatch_time(DISPATCH_TIME_NOW,
                     (int64_t)(kOxideQuicProbeTimeoutMs * NSEC_PER_MSEC)),
       self.queue, ^{
         __strong typeof(self) strongSelf = weakSelf;
         if (strongSelf && strongSelf->_probe == probe)
         {
            [strongSelf cancelProbe];
            [strongSelf scheduleQuicProbe];
         }
       });
}

- (void)quicProbeChangedState:(nw_connection_state_t)state
{
   switch (state)
   {
   case nw_connection_state_ready:
      // The next connection gives QUIC its head start back.
      remember_quic_connect_time(_probe, 1);
      [self cancelProbe];
      [self moveToQuicWhenIdle];
      break;
   case nw_connection_state_invalid:
   case nw_connection_state_waiting:
   case nw_connection_state_failed:
   case nw_connection_state_cancelled:
      [self cancelProbe];
      [self scheduleQuicProbe];
      break;
   default:
      break;
   }
}

// Requests too old to still get an answer are forgotten.
- (BOOL)hasOpenRequest
{
   uint64_t nowNs = clock_gettime_nsec_np(CLOCK_MONOTONIC);
   NSSet<NSNumber *> *tooOld = [self.openRequests
         keysOfEntriesPassingTest:^BOOL(NSNumber *messageID, NSNumber *sentNs,
                                                      BOOL *stop) {
            (void)messageID;
            (void)stop;
            return nowNs - sentNs.unsignedLongLongValue >=
                     kOxideUnansweredBeforeMoveMs * NSEC_PER_MSEC;
         }];
   [self.openRequests removeObjectsForKeys:tooOld.allObjects];
   return self.openRequests.count > 0;
}

// The application signs on over a new connection when this one closes, so it
// closes only between requests.
- (void)moveToQuicWhenIdle
{
   uint64_t idleNs = clock_gettime_nsec_np(CLOCK_MONOTONIC) - self.lastTrafficNs;
   uint64_t neededNs = kOxideIdleBeforeMoveMs * NSEC_PER_MSEC;
   if (idleNs >= neededNs && ![self hasOpenRequest] &&
       self.incomingBytes.length == 0 && self.receiveBuffer.count == 0)
   {
      [self closeOnQueue];
      return;
   }
   nw_connection_t connection = _connection;
   __weak typeof(self) weakSelf = self;
   dispatch_after(
       dispatch_time(DISPATCH_TIME_NOW, (int64_t)neededNs), self.queue, ^{
         __strong typeof(self) strongSelf = weakSelf;
         if (strongSelf && strongSelf.ready &&
             strongSelf->_connection == connection)
         {
            [strongSelf moveToQuicWhenIdle];
         }
       });
}

- (void)setKeepaliveInterval:(uint16_t)seconds
{
   quic_sync(^{
      self->_quicConfig.keepalive_interval_secs = seconds;
      [self configureReadyKeepalive];
   });
}

- (void)configureReadyKeepalive
{
   if (self.currentFallback || self.quicConfig.keepalive_interval_secs == 0 ||
       !self.ready || self.closed || _connection == NULL)
   {
      return;
   }

   nw_protocol_definition_t quicDefinition = nw_protocol_copy_quic_definition();
   if (quicDefinition == NULL)
   {
      return;
   }
   nw_protocol_metadata_t quicMetadata =
       nw_connection_copy_protocol_metadata(_connection, quicDefinition);
   if (quicMetadata != NULL)
   {
      nw_quic_set_keepalive_interval(quicMetadata,
                                     self.quicConfig.keepalive_interval_secs);
   }
}

- (void)handleFailure:(nw_error_t)error
              fallback:(BOOL)attemptedFallback
              terminal:(BOOL)terminalEvent
{
   if (self.closed)
   {
      return;
   }

   self.fallbackTimer += 1;
   if (!attemptedFallback && !terminalEvent && !self.ready &&
       _connection != NULL && [self hasNoNetwork])
   {
      // Having no network says nothing about QUIC. Network.framework connects
      // this same attempt once there is one.
      return;
   }

   BOOL canRetry = self.failedRounds + 1 < self.retryPolicy.max_attempts;
   BOOL connectFailed = !self.ready;
   BOOL forceTcpTls = self.quicConfig.force_tcp_tls;
   if (forceTcpTls && _tlsParameters != NULL && canRetry && connectFailed)
   {
      [self scheduleRetryWithParameters:_tlsParameters fallback:YES];
      return;
   }

   if (!attemptedFallback && connectFailed && self.quicConfig.allow_fallback &&
       _tlsParameters != NULL)
   {
      if (_rival != NULL)
      {
         [self promoteTcpRival];
         self.state = nw_connection_state_preparing;
      }
      else
      {
         [self startAttemptWithParameters:_tlsParameters fallback:YES];
      }
      return;
   }

   if (connectFailed && canRetry)
   {
      [self scheduleRetryWithParameters:_quicParameters fallback:NO];
      return;
   }

   if (error != NULL)
   {
      NSLog(@"Oxide network connection failed transport=%@: %@",
            network_transport_name(self.currentFallback), error);
   }
   if (terminalEvent)
   {
      [self close];
      return;
   }
   self.ready = NO;
   dispatch_semaphore_signal(self.readySignal);
   dispatch_semaphore_signal(self.receiveSignal);
}

- (uint64_t)retryDelayMs
{
   uint64_t exponent = (uint64_t)pow(2.0, (double)(self.failedRounds - 1));
   uint64_t delay_ms = self.retryPolicy.initial_backoff_ms * exponent;
   if (delay_ms > self.retryPolicy.max_backoff_ms)
   {
      delay_ms = self.retryPolicy.max_backoff_ms;
   }
   return delay_ms;
}

- (void)scheduleRetryWithParameters:(nw_parameters_t)parameters
                            fallback:(BOOL)fallback
{
   if (parameters == NULL || self.closed)
   {
      return;
   }

   self.failedRounds += 1;
   uint64_t delay_ms = [self retryDelayMs];
   dispatch_time_t deadline = dispatch_time(
       DISPATCH_TIME_NOW, (int64_t)(delay_ms * NSEC_PER_MSEC));
   NSUInteger expectedAttempt = self.attempt;
   __weak typeof(self) weakSelf = self;
   dispatch_after(deadline, self.queue, ^{
     __strong typeof(self) strongSelf = weakSelf;
     if (!strongSelf || strongSelf.closed)
     {
        return;
     }
     if (strongSelf.attempt != expectedAttempt || strongSelf.ready)
     {
        if (network_debug_enabled())
        {
           NSLog(@"Oxide network retry skipped transport=%@ "
                 @"expected_attempt=%lu current_attempt=%lu ready=%d",
                 network_transport_name(fallback),
                 (unsigned long)expectedAttempt,
                 (unsigned long)strongSelf.attempt,
                 strongSelf.ready ? 1 : 0);
        }
        return;
     }
     [strongSelf startAttemptWithParameters:parameters fallback:fallback];
   });
}

- (BOOL)waitForReady:(uint64_t)timeoutMs
{
   uint64_t deadlineNs = monotonic_deadline_after_ms(timeoutMs);
   __block BOOL ready = NO;
   __block BOOL closed = NO;
   __block BOOL fallback = NO;
   while (YES)
   {
      quic_sync(^{
        ready = self.ready;
        closed = self.closed;
        fallback = self.currentFallback;
      });
      if (ready)
      {
         return YES;
      }
      if (closed)
      {
         return NO;
      }

      uint64_t remainingNs = monotonic_remaining_ns(deadlineNs);
      if (remainingNs == 0)
      {
         break;
      }
      dispatch_time_t deadline =
          dispatch_deadline_for_remaining(remainingNs);
      dispatch_semaphore_wait(_readySignal, deadline);
   }

   if (network_debug_enabled())
   {
      NSLog(@"Oxide network wait ready timeout transport=%@ timeout_ms=%llu "
            @"ready=%d",
            network_transport_name(fallback),
            (unsigned long long)timeoutMs, ready ? 1 : 0);
   }
   return NO;
}

- (BOOL)isWritableOnQueue
{
   return !self.closed && _connection != NULL &&
          (self.ready || (self.currentFallback &&
                          self.state == nw_connection_state_preparing));
}

- (BOOL)waitForWritableConnection:(uint64_t)deadlineNs
{
   __block BOOL writable = NO;
   __block BOOL closed = NO;
   __block BOOL ready = NO;
   __block BOOL fallback = NO;
   while (YES)
   {
      quic_sync(^{
        writable = [self isWritableOnQueue];
        closed = self.closed;
        ready = self.ready;
        fallback = self.currentFallback;
      });
      if (writable)
      {
         return YES;
      }
      if (closed)
      {
         return NO;
      }

      uint64_t remainingNs = monotonic_remaining_ns(deadlineNs);
      if (remainingNs == 0)
      {
         break;
      }
      uint64_t sliceNs = MIN(remainingNs, 50 * NSEC_PER_MSEC);
      dispatch_time_t sliceDeadline =
          dispatch_deadline_for_remaining(sliceNs);
      dispatch_semaphore_wait(_readySignal, sliceDeadline);
   }

   if (network_debug_enabled())
   {
      NSLog(@"Oxide network wait writable timeout transport=%@ "
            @"ready=%d",
            network_transport_name(fallback), ready ? 1 : 0);
   }
   return NO;
}

- (BOOL)sendBytes:(const uint8_t *)data
            length:(size_t)len
       idleTimeout:(uint64_t)idleTimeoutMs
           timeout:(uint64_t)timeoutMs
{
   if (data == NULL || len == 0)
   {
      return NO;
   }
   // With an idle limit, a zero total allows progress for as long as needed.
   uint64_t overallDeadlineNs = timeoutMs == 0 && idleTimeoutMs != 0
      ? UINT64_MAX : monotonic_deadline_after_ms(timeoutMs);
   // Moves on with every piece, up to the overall deadline.
   __block uint64_t deadlineNs =
       MIN(overallDeadlineNs, monotonic_deadline_after_ms(idleTimeoutMs));
   if (![self waitForWritableConnection:deadlineNs])
   {
      return NO;
   }

   __block enum OxideSendOutcome outcome = OxideSendOutcomePending;
   __block nw_connection_t sendConnection = NULL;
   __block BOOL started = NO;
   dispatch_semaphore_t sem = dispatch_semaphore_create(0);
   dispatch_data_t content =
       dispatch_data_create(data, len, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
   // Admission and completion share the callback queue so timeout has one
   // winner and can only cancel the connection that accepted this send.
   quic_sync(^{
     if (monotonic_remaining_ns(deadlineNs) == 0 ||
         ![self isWritableOnQueue])
     {
        return;
     }

     sendConnection = self->_connection;
     started = YES;
     [self noteSentFrame:data length:len];
     // All pieces are queued at once, so no other frame can get between them.
     for (size_t offset = 0; offset < len; offset += kOxideSendPieceBytes)
     {
        size_t pieceLength = MIN(len - offset, kOxideSendPieceBytes);
        BOOL last = offset + pieceLength == len;
        dispatch_data_t piece =
            dispatch_data_create_subrange(content, offset, pieceLength);
        nw_connection_send(
            sendConnection, piece, NW_CONNECTION_DEFAULT_MESSAGE_CONTEXT, true,
            ^(nw_error_t error) {
              if (outcome != OxideSendOutcomePending)
              {
                 return;
              }
              if (monotonic_remaining_ns(deadlineNs) == 0)
              {
                 outcome = OxideSendOutcomeTimedOut;
                 if (self->_connection == sendConnection)
                 {
                    [self closeOnQueue];
                 }
              }
              else if (self.closed || self->_connection != sendConnection)
              {
                 // A late completion may not renew a different stream's request.
                 outcome = OxideSendOutcomeFailed;
              }
              else if (error != NULL)
              {
                 outcome = OxideSendOutcomeFailed;
                 if (network_debug_enabled())
                 {
                    NSLog(@"Oxide network send error transport=%@ "
                          @"len=%zu error=%@",
                          network_transport_name(self.currentFallback), len,
                          error);
                 }
              }
              else if (last)
              {
                 outcome = OxideSendOutcomeSucceeded;
              }
              else
              {
                 deadlineNs = MIN(overallDeadlineNs,
                                  monotonic_deadline_after_ms(idleTimeoutMs));
                 // The request is still on its way, so nothing may count this
                 // connection as idle or the request as forgotten.
                 [self noteSentFrame:data length:len];
                 return;
              }
              dispatch_semaphore_signal(sem);
            });
     }
   });
   if (!started)
   {
      return NO;
   }

   while (YES)
   {
      __block uint64_t remainingNs = 0;
      __block BOOL finished = NO;
      quic_sync(^{
        remainingNs = monotonic_remaining_ns(deadlineNs);
        if (outcome == OxideSendOutcomePending && remainingNs == 0)
        {
           outcome = OxideSendOutcomeTimedOut;
           if (self->_connection == sendConnection)
           {
              [self closeOnQueue];
           }
        }
        // Only a terminal outcome is immutable outside the callback queue.
        finished = outcome != OxideSendOutcomePending;
        if (outcome == OxideSendOutcomeTimedOut && network_debug_enabled())
        {
           NSLog(@"Oxide network send timeout transport=%@ len=%zu "
                 @"idle_timeout_ms=%llu timeout_ms=%llu",
                 network_transport_name(self.currentFallback), len,
                 (unsigned long long)idleTimeoutMs,
                 (unsigned long long)timeoutMs);
        }
      });
      if (finished)
      {
         return outcome == OxideSendOutcomeSucceeded;
      }
      dispatch_semaphore_wait(sem,
                              dispatch_deadline_for_remaining(remainingNs));
   }
}

- (NSData *)popReceived:(uint64_t)timeoutMs
{
   uint64_t deadlineNs = monotonic_deadline_after_ms(timeoutMs);
   dispatch_time_t deadline =
       dispatch_deadline_for_remaining(monotonic_remaining_ns(deadlineNs));
   if (dispatch_semaphore_wait(_receiveSignal, deadline) != 0)
   {
      return nil;
   }

   __block NSData *after = nil;
   __weak typeof(self) weakSelf = self;
   quic_sync(^{
     __strong typeof(self) strongSelf = weakSelf;
     if (strongSelf && strongSelf.receiveBuffer.count > 0)
     {
        after = strongSelf.receiveBuffer.firstObject;
        [strongSelf.receiveBuffer removeObjectAtIndex:0];
        strongSelf.queuedReceiveBytes -= after.length;
     }
   });
   return after;
}

- (void)setReceiveWaker:(OxideQuicReceiveWaker)wake context:(void *)context
{
   quic_sync(^{
     self->_receiveWaker = wake;
     self->_receiveWakerContext = wake != NULL ? context : NULL;
     if (wake != NULL && (self.receiveBuffer.count > 0 || self.closed))
     {
        wake(context);
     }
   });
}

- (void)signalReceiveOnQueue
{
   dispatch_semaphore_signal(_receiveSignal);
   if (_receiveWaker != NULL)
   {
      _receiveWaker(_receiveWakerContext);
   }
}

- (void)startReceiveLoop
{
   if (self.closed || _connection == NULL)
   {
      return;
   }
   nw_connection_t connection = _connection;
   __weak typeof(self) weakSelf = self;
   nw_connection_receive(
       connection, 1, 65536,
       ^(dispatch_data_t content, nw_content_context_t context, bool isComplete,
         nw_error_t receiveError) {
         (void)context;
         __strong typeof(self) strongSelf = weakSelf;
         if (!strongSelf || strongSelf.closed ||
             strongSelf->_connection != connection)
         {
            return;
         }

         if (content != NULL)
         {
            strongSelf.receiveCount += 1;
            strongSelf.awaitingAnswer = NO;
            strongSelf.lastTrafficNs = clock_gettime_nsec_np(CLOCK_MONOTONIC);
            dispatch_data_apply(
                content, ^bool(dispatch_data_t region, size_t offset,
                               const void *buffer, size_t size) {
                  (void)region;
                  (void)offset;
                  if (buffer != NULL && size > 0)
                  {
                     // Report progress even while a frame is incomplete.
                     strongSelf->_metrics.total_bytes += size;
                     [strongSelf.incomingBytes appendBytes:buffer length:size];
                  }
                  return true;
                });
            [strongSelf drainIncomingBytes];
         }

         if (receiveError != NULL)
         {
            if (network_debug_enabled())
            {
               NSLog(@"Oxide network receive error transport=%@ error=%@",
                     network_transport_name(strongSelf.currentFallback),
                     receiveError);
            }
            [strongSelf close];
            return;
         }

         if (isComplete)
         {
            if (network_debug_enabled())
            {
               NSLog(@"Oxide network receive closed transport=%@",
                     network_transport_name(strongSelf.currentFallback));
            }
            [strongSelf close];
            return;
         }
         [strongSelf startReceiveLoop];
       });
}

- (void)drainIncomingBytes
{
   while (self.incomingBytes.length >= 4)
   {
      const uint8_t *bytes = self.incomingBytes.bytes;
      uint32_t frameLength = ((uint32_t)bytes[0]) |
                             ((uint32_t)bytes[1] << 8) |
                             ((uint32_t)bytes[2] << 16) |
                             ((uint32_t)bytes[3] << 24);
      if (frameLength < 16 || frameLength > kOxideMaxFrameBytes)
      {
         if (network_debug_enabled())
         {
            NSLog(@"Oxide network receive invalid frame length "
                  @"transport=%@ length=%u buffered=%lu",
                  network_transport_name(self.currentFallback), frameLength,
                  (unsigned long)self.incomingBytes.length);
         }
         [self.incomingBytes setLength:0];
         [self close];
         return;
      }
      if (self.incomingBytes.length < frameLength)
      {
         return;
      }

      if (self.receiveBuffer.count >= kOxideMaxQueuedReceiveFrames ||
          self.queuedReceiveBytes > kOxideMaxQueuedReceiveBytes ||
          frameLength >
              kOxideMaxQueuedReceiveBytes - self.queuedReceiveBytes)
      {
         NSLog(@"Oxide network receive queue overflow transport=%@ "
               @"frame_length=%u queued_frames=%lu queued_bytes=%lu",
               network_transport_name(self.currentFallback), frameLength,
               (unsigned long)self.receiveBuffer.count,
               (unsigned long)self.queuedReceiveBytes);
         [self.incomingBytes setLength:0];
         [self close];
         return;
      }

      NSData *frame =
          [self.incomingBytes subdataWithRange:NSMakeRange(0, frameLength)];
      _metrics.payload_bytes += frame.length;
      [self.openRequests removeObjectForKey:frame_message_id(frame.bytes)];
      [self.receiveBuffer addObject:frame];
      self.queuedReceiveBytes += frame.length;
      if (network_debug_enabled())
      {
         NSLog(@"Oxide network receive frame transport=%@ length=%lu "
               @"queued=%lu",
               network_transport_name(self.currentFallback),
               (unsigned long)frame.length,
               (unsigned long)self.receiveBuffer.count);
      }
      [self.incomingBytes replaceBytesInRange:NSMakeRange(0, frameLength)
                                    withBytes:NULL
                                       length:0];
      [self signalReceiveOnQueue];
   }
}

- (BOOL)copyMetrics:(struct OxideQuicMetrics *)outMetrics
{
   if (!outMetrics)
   {
      return false;
   }

   __block BOOL ok = NO;
   quic_sync(^{
     *outMetrics = self->_metrics;
     ok = YES;
   });
   return ok;
}

- (void)close
{
   quic_sync(^{
     [self closeOnQueue];
   });
}

- (void)closeOnQueue
{
   if (self.closed)
   {
      return;
   }
   self.ready = NO;
   self.closed = YES;
   self.state = nw_connection_state_cancelled;
   if (_connection != NULL)
   {
      nw_connection_cancel(_connection);
      _connection = NULL;
   }
   if (_rival != NULL)
   {
      nw_connection_cancel(_rival);
      _rival = NULL;
   }
   [self cancelProbe];
   dispatch_semaphore_signal(_readySignal);
   [self signalReceiveOnQueue];
}

- (BOOL)copyClosedState
{
   __block BOOL closed = NO;
   quic_sync(^{
     closed = self.closed;
   });
   return closed;
}

@end

@interface OxideReachabilityMonitor : NSObject
{
   nw_path_monitor_t _monitor;
}

@property(nonatomic, strong) dispatch_queue_t queue;
@property(nonatomic, assign) BOOL reachable;
@property(nonatomic, assign) BOOL expensive;
@property(nonatomic, assign) uint8_t pathKind;

- (instancetype)init;
- (void)start;
- (void)stop;
- (BOOL)copyStatus:(struct OxideReachabilityStatus *)outStatus;

@end

static void emit_oxide_reachability_snapshot(BOOL reachable, uint8_t pathKind,
                                             BOOL expensive)
{
   if (g_oxide_reachability_callback != NULL)
   {
      g_oxide_reachability_callback(reachable ? 1u : 0u, pathKind,
                                    expensive ? 1u : 0u);
   }
}

@implementation OxideReachabilityMonitor

- (instancetype)init
{
   self = [super init];
   if (!self)
   {
      return nil;
   }
   _monitor = NULL;
   _reachable = NO;
   _expensive = NO;
   _pathKind = 3;
   _queue = dispatch_queue_create("com.oxide.platform.network.reachability",
                                  DISPATCH_QUEUE_SERIAL);
   return self;
}

- (void)dealloc
{
   [self stop];
}

- (void)start
{
   if (_monitor != NULL)
   {
      return;
   }
   _monitor = nw_path_monitor_create();
   if (_monitor == NULL)
   {
      return;
   }
   nw_path_monitor_set_queue(_monitor, self.queue);
   __weak typeof(self) weakSelf = self;
   nw_path_monitor_set_update_handler(_monitor, ^(nw_path_t path) {
     __strong typeof(self) strongSelf = weakSelf;
     if (!strongSelf)
     {
        return;
     }
     strongSelf.reachable =
         nw_path_get_status(path) == nw_path_status_satisfied;
     strongSelf.expensive = nw_path_is_expensive(path);
     strongSelf.pathKind = path_kind_for_path(path);
     emit_oxide_reachability_snapshot(strongSelf.reachable, strongSelf.pathKind,
                                      strongSelf.expensive);
   });
   nw_path_monitor_start(_monitor);
}

- (void)stop
{
   if (_monitor != NULL)
   {
      nw_path_monitor_cancel(_monitor);
      _monitor = NULL;
   }
}

- (BOOL)copyStatus:(struct OxideReachabilityStatus *)outStatus
{
   if (outStatus == NULL)
   {
      return NO;
   }
   __block BOOL ok = NO;
   __weak typeof(self) weakSelf = self;
   dispatch_sync(self.queue, ^{
     __strong typeof(self) strongSelf = weakSelf;
     if (!strongSelf)
     {
        return;
     }
     outStatus->reachable = strongSelf.reachable;
     outStatus->expensive = strongSelf.expensive;
     outStatus->path_kind = strongSelf.pathKind;
     ok = YES;
   });
   return ok;
}

@end

static BOOL parse_endpoint(const char *endpoint, NSString **host,
                           uint16_t *port)
{
   if (endpoint == NULL)
   {
      return NO;
   }
   NSString *raw = [NSString stringWithUTF8String:endpoint];
   if (raw.length == 0)
   {
      return NO;
   }

   NSString *mutable = [raw
       stringByTrimmingCharactersInSet:
           [NSCharacterSet whitespaceAndNewlineCharacterSet]];
   if (mutable.length == 0)
   {
      return NO;
   }

   NSString *hostPart = nil;
   NSString *portPart = nil;
   if ([mutable hasPrefix:@"["])
   {
      NSRange closing = [mutable rangeOfString:@"]"
                                        options:NSBackwardsSearch];
      if (closing.location == NSNotFound)
      {
         return NO;
      }
      hostPart = [mutable
          substringWithRange:NSMakeRange(1, closing.location - 1)];
      if (closing.location + 1 < mutable.length &&
          [mutable characterAtIndex:closing.location + 1] == ':')
      {
         portPart = [mutable substringFromIndex:closing.location + 2];
      }
   }
   else
   {
      NSRange colon = [mutable rangeOfString:@":"
                                     options:NSBackwardsSearch];
      if (colon.location != NSNotFound)
      {
         hostPart = [mutable substringToIndex:colon.location];
         portPart = [mutable substringFromIndex:colon.location + 1];
         if ([hostPart containsString:@":"])
         {
            return NO;
         }
      }
      else
      {
         hostPart = mutable;
      }
   }

   if (hostPart.length == 0)
   {
      return NO;
   }
   if (portPart.length == 0)
   {
      return NO;
   }
   uint32_t parsed = 0;
   for (NSUInteger index = 0; index < portPart.length; index++)
   {
      unichar digit = [portPart characterAtIndex:index];
      if (digit < '0' || digit > '9')
      {
         return NO;
      }
      parsed = parsed * 10 + (uint32_t)(digit - '0');
      if (parsed > UINT16_MAX)
      {
         return NO;
      }
   }
   if (parsed == 0)
   {
      return NO;
   }

   *host = hostPart;
   *port = (uint16_t)parsed;
   return YES;
}

OxideQuicHandle oxide_ios_quic_connect(
    const char *endpoint,
    const struct OxideQuicConfig *cfg,
    const struct OxideQuicRetryPolicy *retry,
    const struct OxideQuicTlsConfig *tls)
{
   if (cfg == NULL || retry == NULL || retry->max_attempts == 0)
   {
      return NULL;
   }
   NSString *host = nil;
   uint16_t port = 0;
   if (!parse_endpoint(endpoint, &host, &port))
   {
      return NULL;
   }

   OxideQuicConnection *connection = [[OxideQuicConnection alloc]
       initWithEndpoint:host
                   port:port
                    cfg:cfg
                  retry:retry
                    tls:tls];
   if (!connection)
   {
      return NULL;
   }
   [connection start];
   return (void *)CFBridgingRetain(connection);
}

bool oxide_ios_quic_metrics(OxideQuicHandle handle,
                              struct OxideQuicMetrics *outMetrics)
{
   if (handle == NULL || outMetrics == NULL)
   {
      return false;
   }
   OxideQuicConnection *connection =
       (__bridge OxideQuicConnection *)handle;
   return [connection copyMetrics:outMetrics];
}

bool oxide_ios_quic_wait_ready(OxideQuicHandle handle,
                                 uint64_t timeout_ms)
{
   if (handle == NULL)
   {
      return false;
   }
   OxideQuicConnection *connection =
       (__bridge OxideQuicConnection *)handle;
   return [connection waitForReady:timeout_ms];
}

void oxide_ios_quic_set_keepalive_interval(OxideQuicHandle handle, uint16_t seconds)
{
   if (handle != NULL && seconds > 0)
   {
      OxideQuicConnection *connection = (__bridge OxideQuicConnection *)handle;
      [connection setKeepaliveInterval:seconds];
   }
}

void oxide_ios_quic_close(OxideQuicHandle handle)
{
   if (handle == NULL)
   {
      return;
   }
   OxideQuicConnection *connection =
       (__bridge_transfer OxideQuicConnection *)handle;
   [connection close];
}

bool oxide_ios_quic_send(OxideQuicHandle handle,
                           const uint8_t *data,
                           size_t len,
                           uint64_t idle_timeout_ms,
                           uint64_t timeout_ms)
{
   if (handle == NULL || data == NULL || len == 0)
   {
      return false;
   }
   OxideQuicConnection *connection =
       (__bridge OxideQuicConnection *)handle;
   return [connection sendBytes:data
                         length:len
                    idleTimeout:idle_timeout_ms
                        timeout:timeout_ms];
}

bool oxide_ios_quic_recv(OxideQuicHandle handle,
                           uint8_t *buffer,
                           size_t buffer_len,
                           size_t *out_len,
                           uint64_t timeout_ms)
{
   if (handle == NULL || buffer == NULL || out_len == NULL)
   {
      return false;
   }

   OxideQuicConnection *connection =
       (__bridge OxideQuicConnection *)handle;
   NSData *payload = [connection popReceived:timeout_ms];
   if (payload == nil || payload.length == 0)
   {
      return false;
   }

   if (payload.length > buffer_len)
   {
      return false;
   }
   memcpy(buffer, payload.bytes, payload.length);
   *out_len = payload.length;
   return true;
}

int32_t oxide_ios_quic_poll_recv(OxideQuicHandle handle,
                                   uint8_t *buffer,
                                   size_t buffer_len,
                                   size_t *out_len)
{
   if (out_len != NULL)
   {
      *out_len = 0;
   }
   if (handle == NULL || buffer == NULL || out_len == NULL)
   {
      return OXIDE_IOS_QUIC_POLL_TERMINAL;
   }

   OxideQuicConnection *connection =
       (__bridge OxideQuicConnection *)handle;
   NSData *payload = [connection popReceived:0];
   if (payload == nil)
   {
      return [connection copyClosedState]
                 ? OXIDE_IOS_QUIC_POLL_TERMINAL
                 : OXIDE_IOS_QUIC_POLL_IDLE;
   }
   if (payload.length > buffer_len)
   {
      NSLog(@"Oxide network poll buffer too small frame_length=%lu "
            @"buffer_length=%zu",
            (unsigned long)payload.length, buffer_len);
      [connection close];
      return OXIDE_IOS_QUIC_POLL_TERMINAL;
   }

   memcpy(buffer, payload.bytes, payload.length);
   *out_len = payload.length;
   return OXIDE_IOS_QUIC_POLL_FRAME;
}

void oxide_ios_quic_set_receive_waker(OxideQuicHandle handle,
                                      OxideQuicReceiveWaker wake,
                                      void *context)
{
   if (handle != NULL)
   {
      OxideQuicConnection *connection = (__bridge OxideQuicConnection *)handle;
      [connection setReceiveWaker:wake context:context];
   }
}

OxideReachabilityHandle oxide_ios_reachability_start(void)
{
   OxideReachabilityMonitor *monitor =
       [[OxideReachabilityMonitor alloc] init];
   if (!monitor)
   {
      return NULL;
   }
   [monitor start];
   return (void *)CFBridgingRetain(monitor);
}

bool oxide_ios_reachability_poll(
    OxideReachabilityHandle handle,
    struct OxideReachabilityStatus *outStatus)
{
   if (handle == NULL || outStatus == NULL)
   {
      return false;
   }
   OxideReachabilityMonitor *monitor =
       (__bridge OxideReachabilityMonitor *)handle;
   return [monitor copyStatus:outStatus];
}

void oxide_ios_reachability_close(OxideReachabilityHandle handle)
{
   if (handle == NULL)
   {
      return;
   }
   OxideReachabilityMonitor *monitor =
       (__bridge_transfer OxideReachabilityMonitor *)handle;
   [monitor stop];
}

void oxide_host_net_set_reachability_callback(OxideReachabilityCallback callback)
{
   g_oxide_reachability_callback = callback;
}

int32_t oxide_host_net_start_reachability(void)
{
   if (g_oxide_reachability_monitor == nil)
   {
      g_oxide_reachability_monitor = [[OxideReachabilityMonitor alloc] init];
      if (g_oxide_reachability_monitor == nil)
      {
         return -1;
      }
      [(OxideReachabilityMonitor *)g_oxide_reachability_monitor start];
   }

   struct OxideReachabilityStatus snapshot;
   memset(&snapshot, 0, sizeof(snapshot));
   if ([(OxideReachabilityMonitor *)g_oxide_reachability_monitor
           copyStatus:&snapshot])
   {
      emit_oxide_reachability_snapshot(snapshot.reachable, snapshot.path_kind,
                                       snapshot.expensive);
   }
   return 0;
}

void oxide_host_net_stop_reachability(void)
{
   if (g_oxide_reachability_monitor != nil)
   {
      [(OxideReachabilityMonitor *)g_oxide_reachability_monitor stop];
      g_oxide_reachability_monitor = nil;
   }
}
