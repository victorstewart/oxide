# renderer-api tests `scene3d_tests.rs`

## Intention and purpose
- Prove the shared Scene3D projection rounds its focal length the same way on every target.

## Relation to the rest of the code
- Protects `oxide-renderer-api::scene3d::perspective`, which the Metal and WebGPU backends re-export.

## Entry points list
- `perspective_rounds_the_focal_length_after_the_reciprocal`
  Freezes the `f32` bits of a 32° focal length and checks that the x scale divides it by the aspect ratio.

## Changelog

- 2026-12-07: added the focal-length rounding regression test.
