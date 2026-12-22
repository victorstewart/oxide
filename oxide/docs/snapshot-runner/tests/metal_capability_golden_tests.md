# oxide-snapshot-runner tests `metal_capability_golden_tests.rs`

## Intention and purpose

These macOS tests freeze the capability-specific Metal single-sample and BGRA10_XR EDR paths required by C03. Metal has no MSAA path: `oxide_renderer_api::FRAME_SAMPLE_COUNT` makes every backend draw single-sample.

## Relation to the rest of the code

They render the same asymmetric rounded rectangle through production `MetalRenderer` configurations and use snapshot-feature color-target readback.

## Entry points list

- `metal_single_sample_has_exact_capability_golden`
- `metal_edr_formats_have_exact_raw_field_golden`

## Logic narrative

The single-sample test freezes the analytic-coverage edge image that every backend must match. The EDR test renders to BGRA10_XR and to the default BGR10_XR, requires both to match one golden, decodes their XR10 components using Apple's `(value - 384) / 510` mapping, and therefore protects the extended-range target path without pretending it is an sRGB screenshot.

## Preconditions and postconditions

The macOS Metal device must support BGRA10_XR and BGR10_XR. Both capability images match exactly.

## Edge cases and failure modes

Capability fallback, wrong target format, resolve failure, packed-channel drift, or systematic edge changes fail explicitly.

## Concurrency and memory behavior

Each test owns its renderer. Snapshot-only readback waits for a dedicated blit after the submitted frame.

## Performance notes

These are correctness checks outside production builds and frame paths.

## Feature flags and cfgs

The integration test is macOS-only and uses `renderer-metal/snapshot-tests` through snapshot-runner's dependency configuration.

## Testing and benchmarks

Run `cargo test --locked -p oxide-snapshot-runner --test metal_capability_golden_tests`.

## Examples

Set `UPDATE_GOLDENS=1` only to review an intentional capability-image update.

## Changelog

- 2026-12-22: the EDR golden covers BGR10_XR as well as BGRA10_XR.
- 2026-12-08: removed the 4x MSAA case and `metal_msaa4x.png`; every backend now draws single-sample.
- 2026-08-09: refreshed the exact single-sample, MSAA, and EDR fixtures after the source-over alpha correction.
- 2026-07-12: added exact single-sample, 4x MSAA, and packed BGRA10_XR EDR goldens.
