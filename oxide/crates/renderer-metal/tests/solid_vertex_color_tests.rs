fn compact(source: &str) -> String
{
   source.chars().filter(|ch| !ch.is_whitespace()).collect()
}

#[test]
fn solid_shader_inherits_zero_and_interpolates_nonzero_vertex_color()
{
   let shader = compact(include_str!("../shaders/solid.metal"));

   assert!(shader.contains("constantSolidUniform&uni[[buffer(1)]]"));
   // Zero inherits the linear uniform; nonzero vertex colors are sRGB bytes.
   // Both enter the output domain per vertex so gradients interpolate in the
   // selected blend space; the fragment writes them as is.
   let output = "o.rgba=all(in.rgba==float4(0.0))?source_to_output(uni.color):vertex_color_to_output(in.rgba);";
   assert_eq!(shader.matches(output).count(), 2);
   assert!(shader.contains("fragmentfloat4f_solid(SolidVSOutin[[stage_in]]){returnin.rgba;}"));
   assert!(!shader.contains("constantSolidUniform&uni[[buffer(0)]]"));
}
