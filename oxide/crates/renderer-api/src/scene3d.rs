//! Scene3D projection shared by the native and browser renderers.

/// Column-major 4×4 matrix used by the Scene3D shaders.
pub type Mat4 = [[f32; 4]; 4];

#[must_use]
pub fn perspective(fovy_rad: f32, aspect: f32, near: f32, far: f32) -> Mat4
{
   // Round the focal length once. Rounding the tangent to f32 before its
   // reciprocal gave distinct projections across targets and optimization levels.
   let focal = (f64::from(fovy_rad) * 0.5).tan().recip() as f32;
   let nf = 1.0 / (near - far);
   [
      [focal / aspect, 0.0, 0.0, 0.0],
      [0.0, focal, 0.0, 0.0],
      [0.0, 0.0, (far + near) * nf, -1.0],
      [0.0, 0.0, (2.0 * far * near) * nf, 0.0],
   ]
}
