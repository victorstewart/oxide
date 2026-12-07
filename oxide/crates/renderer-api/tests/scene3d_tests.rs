use oxide_renderer_api::scene3d::perspective;

#[test]
fn perspective_rounds_the_focal_length_after_the_reciprocal()
{
   let projection = perspective(32.0_f32.to_radians(), 2.0, 0.05, 20.0);
   assert_eq!(projection[1][1].to_bits(), 0x405f_31cc);
   assert_eq!(projection[0][0], projection[1][1] * 0.5);
}
