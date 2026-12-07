# oxide-renderer-api::scene3d

## Intention and purpose

`scene3d` holds the Scene3D projection math that the Metal and WebGPU backends share, so both renderers project a scene identically.

## Public data model

- `Mat4`
  - Column-major 4x4 matrix used by the Scene3D shaders on every backend.
- `perspective(fovy_rad, aspect, near, far) -> Mat4`
  - Right-handed perspective projection with clip-space depth from `-1` to `1`.

## Design notes

The focal length is computed in `f64` and rounded to `f32` once, after the reciprocal. Rounding the tangent to `f32` first gave different projections across targets and optimization levels, which broke Metal and WebGPU parity.

`oxide-renderer-metal::scene3d` and `oxide-renderer-web::scene3d` re-export `Mat4` and `perspective` from here.

## Testing

`crates/renderer-api/tests/scene3d_tests.rs` freezes the bits of one focal length.

## Changelog

- 2026-12-07: moved `Mat4` and `perspective` here from the Metal and WebGPU backends.
