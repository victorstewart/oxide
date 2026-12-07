# Apple benchmark

Oxide against UIKit (iOS) and AppKit (macOS) on identical scenes. See
`benchmarks/CONTRACT.md` for the battery, metrics and equivalence rules.

| Path | Contents |
| --- | --- |
| `Shared/` | scene model, battery driver, metrics, app shells (all four apps) |
| `Oxide/` | CAMetalLayer adapter and C header for the runtime |
| `UIKit/`, `AppKit/` | native adapters |
| `runtime/` | `oxide-bench-runtime`, the Oxide static library |
| `App/iOS`, `App/macOS` | entry points and Info.plists |
| `project.yml` | XcodeGen spec for `AppleBench.xcodeproj` |

Run everything from the Rust workspace:

```sh
cargo xtask bench apple --platform ios                       # paired physical iPhone
cargo xtask bench apple --platform ios --simulator <UDID>    # diagnostic
cargo xtask bench apple --platform macos
cargo xtask bench apple --platform macos --cases text,scroll-l --repeats 4
```

`--quick` shortens each window to 0.4 s for smoke runs; `--no-build` reuses the
last build; `--no-capture` skips the visual capture launch; `--threads` adds
per-thread CPU (by thread or dispatch-queue name) to every run; `--arg VALUE`
appends one launch argument to both apps and may repeat.

Launching an app by hand runs the full battery and then shows a summary table.
The driver accepts `-oxb-cases LIST`, `-oxb-quick`, `-oxb-capture`, `-oxb-exit`,
`-oxb-run-id ID` and, on macOS, `-oxb-output DIR`. It prints one `OXB` JSON line
per run and writes `results.jsonl` under `Documents/oxb/<run id>` (iOS) or the
output directory (macOS).

After editing `project.yml`, run `xcodegen generate` in this directory.
