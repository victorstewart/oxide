# Sixteen-case Apple comparison contract

The Apple comparison harness has one named sixteen-case registry. It keeps shared
geometry, font bytes, image bytes, colors, state timelines, and checkpoint semantics
between the Oxide and UIKit adapters. It does not change Oxide production APIs or
renderer policy.

| Group | Cases | Workload coverage |
| --- | --- | --- |
| Core | `shapes`, `text`, `local`, `images`, `animation`, `scroll` | clipping/transparency, wrapped and changing text, local control updates, image crop/scale, card animation, and 1,000-row virtualization |
| Visual | `visual-controls`, `visual-editing`, `visual-typography`, `visual-composition`, `visual-layout`, `visual-pickers`, `visual-opacity`, `visual-images`, `visual-geometry`, `visual-editing-edges` | production controls/editing, shaping/wrapping, clips/layers, layout/collection mutation, picker dynamics, group opacity, image generation, fractional geometry, and input edge cases |

All content is 390 × 844 logical points at 3×. Core checkpoints are 0, 10, and
19.9 seconds; visual checkpoints are 0, 1, and 2. The visual review must retain
matching content, geometry, clipping, order, color, transitions, and resource
restoration. A faster result that changes these properties is invalid.

## Admission and recording

Before a physical recording, provide current-run external visual evidence to
`cargo xtask ios compare-core`. The runner validates the source hash, all selected
checkpoint hashes, and executable hashes when the evidence producer recorded them.
The energy sweep separately requires a human-reviewed external qualification bundle
whose established predicate is `normal_and_stall_probes_valid: true` and
`energy_captures_in_quartet: 4`. Callback timing, simulator output, GPU completion,
or a native-macOS receipt alone is insufficient presentation admission evidence.

A normal case uses five seconds warmup, twenty seconds measured, and five seconds
settled, with five alternating Oxide/UIKit pairs and at most one replacement pair.
Use a Release build, the same physical ProMotion iPhone, matched native-refresh
requests, fixed brightness, nominal thermal state, and no interaction. Keep all
outputs outside Git in a new directory. The scorecard records unavailable or blocked
metrics rather than manufacturing a comparison claim.

The reusable native-macOS background/offscreen tools are diagnostic. They preserve
the same workloads and resource/capture checks, but do not measure or claim iPhone
presentation latency. Foreground native-Mac receipts keep their own drawable and
presentation accounting.

The comparison harness preserves its shared fixtures, hosts, reducers, visual
goldens, and physical-device restrictions. Historical benchmark evidence is not an
admission dependency.

## Delivery and resource decisions

The ordinary five-pair report retains every selected case. Continuous cases
report attributable presentation intervals. Sparse visual transitions retain
individual action latencies, with a p95 headline only for a complete cohort
of at least twenty observations. Synthetic scroll and OS-driven scroll have
separate identities. Latency from real input requires the timestamp of a
changed move and the actual presentation of that generation. Keep per-pair
resource differences, their observed range, sample coverage and a practical
margin beside a directional result. An observed range across five pairs is
descriptive uncertainty.

The optional image, capacity and input profiles are phases of the existing
cases. Match profile, device, signed executable, fixture and reviewed output
before scoring. Separate idle holds from active motion. Report CPU in process
core time, footprint in bytes and energy in whole-device battery percentage
points. Energy uses a counterbalanced quartet with pre/post controls, a
complete matching attempt and contemporaneous delivered-quality evidence.
Retain unequal trajectories, lost updates, missing presentation attribution,
visual mismatches and unstable controls as explicit limitations.

The scroll energy gate permits up to 25% difference in measured gesture
duration and travel, and one row difference at the ends of the observed row
range. Both paths must interrupt inertia, reverse, settle, and provide complete
attribution for the targeted updates. Compare the paired active presentation
interval and changed-input latency within one 120 Hz display period. Use the
observed maximum below twenty events. These are comparison tolerances, and the
scorecard retains the underlying values.
