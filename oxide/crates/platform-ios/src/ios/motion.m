#import <CoreMotion/CoreMotion.h>
#import <Foundation/Foundation.h>
#import <stdbool.h>
#import <stddef.h>
#import <stdint.h>

typedef struct {
  double pressure_pa;
  double relative_altitude_m;
  uint64_t timestamp_ms;
  uint8_t has_pressure;
  uint8_t has_relative_altitude;
  uint8_t has_stationary;
  uint8_t stationary;
} OxideMotionSample;

_Static_assert(sizeof(OxideMotionSample) == 32,
               "OxideMotionSample ABI size changed");
_Static_assert(_Alignof(OxideMotionSample) == 8,
               "OxideMotionSample ABI alignment changed");

static void (*g_motion_callback)(const OxideMotionSample *) = NULL;
static CMAltimeter *g_altimeter = nil;
static CMMotionActivityManager *g_activity = nil;
static NSOperationQueue *g_queue = nil;
static bool g_is_running = false;

void oxide_host_set_motion_callback(void (*cb)(const OxideMotionSample *)) {
  g_motion_callback = cb;
}

int32_t oxide_host_motion_start(void) {
  if (![CMAltimeter isRelativeAltitudeAvailable]) {
    return 1;
  }

  if (g_altimeter == nil) {
    g_altimeter = [[CMAltimeter alloc] init];
    g_queue = [[NSOperationQueue alloc] init];
    // Samples are read in the order they were taken.
    g_queue.maxConcurrentOperationCount = 1;
  }

  if (g_is_running) {
    return 0;
  }

  [g_altimeter
      startRelativeAltitudeUpdatesToQueue:g_queue
                              withHandler:^(CMAltitudeData *_Nullable data,
                                            NSError *_Nullable error) {
                                if (data == nil || error != nil) {
                                  return;
                                }

                                OxideMotionSample sample = {0};
                                sample.timestamp_ms =
                                    (uint64_t)(data.timestamp * 1000.0);

                                if (data.pressure != nil) {
                                  sample.has_pressure = 1;
                                  sample.pressure_pa = data.pressure.doubleValue *
                                                       1000.0;
                                } else {
                                  sample.has_pressure = 0;
                                  sample.pressure_pa = 0.0;
                                }

                                if (data.relativeAltitude != nil) {
                                  sample.has_relative_altitude = 1;
                                  sample.relative_altitude_m =
                                      data.relativeAltitude.doubleValue;
                                } else {
                                  sample.has_relative_altitude = 0;
                                  sample.relative_altitude_m = 0.0;
                                }

                                if (g_motion_callback != NULL) {
                                  g_motion_callback(&sample);
                                }
                              }];

  // Activity needs the same permission as the altimeter. It reports each change,
  // and the current activity once updates start.
  if ([CMMotionActivityManager isActivityAvailable]) {
    if (g_activity == nil) {
      g_activity = [[CMMotionActivityManager alloc] init];
    }
    [g_activity
        startActivityUpdatesToQueue:g_queue
                        withHandler:^(CMMotionActivity *_Nullable activity) {
                          if (activity == nil || g_motion_callback == NULL) {
                            return;
                          }

                          // A car at a red light is automotive and stationary.
                          bool moving = activity.walking || activity.running ||
                                        activity.cycling || activity.automotive;
                          bool resting = activity.stationary && !moving &&
                                         activity.confidence !=
                                             CMMotionActivityConfidenceLow;
                          // Picking the phone up is often unknown. The last
                          // judgement stands until the system is sure again.
                          if (!moving && !resting) {
                            return;
                          }

                          OxideMotionSample sample = {0};
                          sample.timestamp_ms =
                              (uint64_t)(activity.timestamp * 1000.0);
                          sample.has_stationary = 1;
                          sample.stationary = resting ? 1 : 0;
                          g_motion_callback(&sample);
                        }];
  }

  g_is_running = true;
  return 0;
}

void oxide_host_motion_stop(void) {
  if (g_altimeter != nil && g_is_running) {
    [g_altimeter stopRelativeAltitudeUpdates];
    [g_activity stopActivityUpdates];
    g_is_running = false;
  }
}

uint8_t oxide_host_motion_is_active(void) {
  return g_is_running ? 1 : 0;
}
