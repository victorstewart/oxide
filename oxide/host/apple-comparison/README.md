# Apple comparison suite

The optional Apple comparison suite runs the same sixteen named workloads through Oxide
and UIKit. It is a benchmark harness, not a production host or a renderer policy.

## Workloads

The shared registry contains these cases:

- Core: `shapes`, `text`, `local`, `images`, `animation`, and `scroll`.
- Visual boards: `visual-controls`, `visual-editing`, `visual-typography`,
  `visual-composition`, `visual-layout`, `visual-pickers`, `visual-opacity`,
  `visual-images`, `visual-geometry`, and `visual-editing-edges`.

The Rust runtime owns the same list as the native macOS runner. `fixtures/core.json`
and `fixtures/visual.json`, the bundled Noto font, and the PNG assets are shared by
the iOS adapters and the runtime. Each core case uses the 390 × 844 point, 3× fixture
timeline; visual boards use checkpoints 0, 1, and 2.

## Current-run admission

A physical comparison requires explicit current-run visual evidence. The manifest is
never read from a dated directory in this repository. `--visual-evidence PATH` names a
JSON manifest with the current `source_sha256`, per-case checkpoint hashes/statuses,
and, when available, `device_binaries.oxide` and `device_binaries.uikit` executable
SHA-256 values.

The command validates source, checkpoint, and available executable identities before
recording. Outputs must be a new directory outside Git:

```sh
cargo xtask ios compare-core \
  --visual-evidence /absolute/current-run/visual-evidence.json \
  --output /absolute/current-run/comparison
```

Pass `--case NAME` one or more times for a focused subset. With no `--case`, the
command records all sixteen cases. It builds or accepts matching Release iPhone app
bundles, requires the physical ProMotion iPhone, and retains identities, raw traces,
per-run metrics, and the generated scorecard under the output directory.

The energy sweep takes a separate `--qualification PATH` current-run, human-reviewed
bundle. It retains the established `normal_and_stall_probes_valid: true` and
`energy_captures_in_quartet: 4` predicate before recording. Qualification receipts and
identity checks remain external inputs; they do not turn simulator captures, callback
intervals, or native-macOS timings into iPhone presentation evidence.

The reusable `--pilot-renewal` qualification command can start with no history. It
records normal/stall presentation probes and an energy quartet, then requires review
of repeatability and control variation. Optional `--pilot-history` and `--pilot-resume`
inputs preserve validated recordings within the cumulative attempt bound; no specific
historical campaign or exact count of old attempts is required.

## Native macOS diagnostics

`macos-runner` and `tools/run_macos.py` use the same sixteen fixtures for bounded
native-Mac receipts, captures, and process-scoped profiling. Foreground runs include
drawable/presentation behavior. Offscreen runs isolate renderer throughput and do not
claim display cadence or iPhone comparison results. Capture readback is outside the
timed population.

## Project contents

`CoreComparison` builds both adapters from the shared project. `CoreHostBridge.m`
links the Rust static library for the Oxide app; the UIKit adapter uses the same
fixtures directly. `scripts/guard-cargo-target.sh` protects the Xcode Cargo target,
and the visual capture/color scripts validate the simulator checkpoint review path.

## Focused iPhone profiles

Each profile uses one of the existing sixteen cases. Omit the profile to replay
its original workload. Use the same signed Release products for visual review
and acquisition.

| Case | Profile | Work and observations |
| --- | --- | --- |
| `scroll` | `scroll-input` | Two window-coordinate drags through the OS in a 1,000-row collection. Receipts retain raw touch phases, release offsets, rows, interruption during deceleration and settle. Input latency requires a changed generation with a unique actual presentation. |
| `images` | `images-lifecycle` | A fresh process opens two local images, reveals two others, releases the page, reopens the originals and settles. Records phase footprint, completed submissions and actual content-presentation timing where attributable. Standalone XCTest records executable entry to its first accepted zoom tap. |
| `local` | `local-capacity` | Four seconds each of idle, 10 Hz sparse work, 30 Hz, 60 Hz and settled idle. The 20-second cycle repeats in longer recordings. Phase receipts keep CPU, interrupt wakeups, entry/end and sampled peak footprint, requested/submitted counts and time to pause the display link. |

From the Rust workspace, build the UI tests for the chosen physical iPhone with
the `CoreComparison` scheme and Release configuration. Use the
architecture-specific `.xctestrun` under the resulting `Build/Products`. The
runner prepares a copy for each run and arms XCTest before launching the measured
app. The named run-begin signal starts the gesture sequence.

The armed scroll driver drags up the center of the window from 74% to 30% of
its height in 220 ms. It waits 50 ms after XCTest confirms the lift, then
drags down from 28% through 66% and 72% at 270 and 400 ms. Only the signed UI
test runner uses the Xcode 27.2 event-synthesis interfaces. An unavailable
interface fails the test. Standalone visual review uses ordinary coordinate
drags so it can capture the initial, forward and reversed states.

```sh
cargo xtask ios compare-core --case scroll --profile scroll-input \
  --device "$IPHONE_UDID" --apps "$PRODUCTS/Release-iphoneos" \
  --input-xctestrun "$SIGNED_TEST_PLAN" --visual-evidence "$REVIEW" --output "$NEW_OUTPUT"
```

For local and images, `scripts/capture-resource-phases.py --profile PROFILE
--device UDID --products RELEASE_PRODUCTS --output NEW_DIRECTORY` produces a
physical review manifest. Each screenshot is bracketed by matching phase and run
receipts. For scroll, use the standalone UI test with
`scripts/prepare-input-driver.py TEMPLATE PLAN SIDE RUN_ID --direct --visual-review`.
Launch the scroll app with the same ID and the scroll-input profile before running
the test. Export its initial, forward and reversed attachments as `initial.png`,
`forward.png` and `reversed.png` under each side directory. Retain the device
UDID, profile, run ID and executable SHA-256 in `review.json` beside them, and pass
their parent to `capture-resource-phases.py --scroll-captures`. The screenshots
belong to a separate correctness pass. Review the two sides and repeated cycles
before marking a case passed. A blocked case carries the exact reason.

The image UI test also supports standalone fresh launches and external trace
coordination. Standalone accepted-input latency includes the delay until XCTest
actually sends the first tap. A traced launch that waits for the recorder reports
screen-open timing separately. The eviction step releases the app's page references
and renderer handles. OS filesystem cache state is uncontrolled.

## Visual transitions and restoration

`scripts/capture-visual-boards.py` advances each visual case through stages
0, 1, 2 and 0 in one process per framework and waits for stable fixture pixels.
`restoration.json` reports decoded initial/restored equality. The separate
`scripts/capture-visual-motion.py --device SIMULATOR_UDID --products SIM_PRODUCTS
--case visual-controls --output NEW_DIRECTORY` samples the live board around the
two- and four-second transitions. It retains the actual screenshot time bounds,
decoded viewport changes, timestamped filmstrips and timed receipts.
Both scripts require Pillow. Use an environment where it is installed.

## Matched native Mac control

Build `cargo build --release -p oxide-macos-comparison`. Run
`tools/run_macos_opaque_tiles.py --binary target/release/oxide-macos-comparison
--output NEW_DIRECTORY --repeats 5` from the Rust workspace with Python and
Pillow. Each fresh foreground process draws the same 64 overlapping opaque
tiles at the screen's native scale and mutates eight per generation. Review
decoded color-managed initial, changed and restored frames, visibility, equal
submitted work, CPU and footprint. Oxide's drawable presentation callbacks and
Core Animation's transaction submissions have different scopes. Process CPU
excludes WindowServer work.

The visual-board capture also writes a candidate `visual-evidence.json`. Its
restoration records bind each restored screenshot to its run ID, stage sequence
and decoded initial/restored pixel hashes. The runner verifies the restoration
artifact for every selected visual board. Merge separately captured selected
cases only when their source and build identities agree.

Ordinary and diagnostic measured windows sample app physical footprint at 1 Hz
on both sides. The reported maximum is a sampled maximum. Whole-device energy
recordings omit this process sampler.
