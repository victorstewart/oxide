# Apple benchmark contract

`host/apple-bench` compares Oxide with UIKit on iOS and with AppKit on macOS. Each
platform has two apps built from one shared Swift driver. Only the framework
adapter differs.

## Equivalence

- One scene model (`Shared/BenchScene.swift`) produces every item, string and
  per-frame mutation. The Oxide adapter forwards it to `oxide-bench-runtime`; the
  UIKit and AppKit adapters apply it to views. Application work is identical.
- Both sides use the bundled Noto Sans font, the same four images, the same sRGB
  colors and the same geometry, at the device's native scale and full screen
  (iOS) or a 1280 x 800 point window (macOS). Both read the font from the app
  bundle; Oxide maps the file read-only, as Core Text does, so neither
  executable carries it.
- The native sides are idiomatic: one view or control per element, cell reuse
  for scrolling, and Core Animation keyframes for the `keyframes` case. Oxide
  uses its elements, `CollectionView`, and retained chunks with property slots.
- A separate capture launch writes each run's first frame from both sides. The
  report shows the sampled visual difference. A large difference means the
  case is not equivalent; investigate it before quoting that row.

## Battery

| Case | Tiers | Work per frame |
| --- | --- | --- |
| `rects` | 28, 14, 8 pt cells | 1/8 of rounded rects recolored |
| `text` | 14, 11, 9 pt labels | 1/8 of labels retexted |
| `controls` | 1/8, 1/2, all cells | label, slider, progress and switch updates |
| `images` | 96, 64, 32 pt tiles | every clipped tile zoomed and panned |
| `animation` | three card sizes | every card's transform and opacity set by the app |
| `keyframes` | three card sizes | same curve; UIKit/AppKit hand it to Core Animation |
| `scroll` | 1, 2, 4 columns | 2,000-row grid scrolled at 2,400 pt/s |
| `churn` | three card sizes | 1/4 of cards destroyed and recreated |
| `idle` | one | static controls screen |

Every run mounts its scene (timed as setup), warms up for 0.5 s, measures 2 s on
a 120 Hz display link, then unmounts (timed as teardown). The whole battery runs
in one launch per side in about 75 seconds.

The native sides tick on `CADisplayLink`. Oxide presents as a product host
should. The host builds the renderer (device, shader library, pipelines and
images) on a background thread from the first line of `main`, overlapping the
framework's own launch. The launch's first frame presents through
`nextDrawable` at once. From the first animated run on, one `CAMetalDisplayLink`
at a frame latency of two, paused between runs, hands each frame a drawable
that is already free, so the main thread never blocks in `nextDrawable`. Later
mount frames draw on the link's first update, and their time and footprint are
added to setup. This order favors time to first frame over memory: the link
keeps its own drawable pool, about 15 MB at 1320 x 2868, beside the one the
first frame used. The capture launch keeps `nextDrawable` throughout because it
reads every mount frame back synchronously.

## Metrics

Setup and teardown time; per-frame main-thread CPU time p50/p95/p99/max, from
the display-link callback through the explicit layout and Core Animation commit
on the native side or encode and submit on the Oxide side; per-frame wall time,
which also counts blocking such as waiting for a drawable; display-link callbacks missed
because the main thread overran; process CPU per wall second; kernel-billed
process energy; interrupt wakeups; process instructions per second, effective
clock (cycles per CPU second) and the share of CPU time on performance cores,
which separate more work from the same work on slower cores; footprint after
setup and sampled peak;
Oxide command-buffer GPU time. Per launch: executable size, footprint at
launch, and process start to first frame. On macOS each run is bracketed by
WindowServer CPU from `ps`, which includes other apps.

UIKit/AppKit composite in the render server, outside the app. In-app CPU and
energy therefore undercount the native side, most visibly for `keyframes`.
Quote those columns as app-side cost only.

## Recording

`cargo xtask bench apple --platform ios|macos` builds, installs, runs the capture
launch, then `--repeats` launches per side in alternating order, and writes
`report.md` and `report.json` with per-run medians. Official iOS numbers come
from a physical ProMotion iPhone at nominal thermal state with Low Power Mode
off. Simulator results are diagnostic. Results stay outside Git, under
`artifacts/` or `target/`.
