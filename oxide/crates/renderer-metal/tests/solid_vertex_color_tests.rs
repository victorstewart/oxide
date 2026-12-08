fn compact(source: &str) -> String
{
   source.chars().filter(|ch| !ch.is_whitespace()).collect()
}

#[test]
fn solid_shader_inherits_zero_and_interpolates_nonzero_vertex_color()
{
   let shader = compact(include_str!("../shaders/solid.metal"));

   assert!(shader.contains("constantSolidUniform&uni[[buffer(1)]]"));
   assert!(shader.contains("all(in.rgba==float4(0.0))?uni.color:in.rgba"));
   // Colors are converted to the output domain per vertex so gradients
   // interpolate in the selected SDR blend space; the fragment writes them as is.
   assert_eq!(shader.matches("o.rgba=source_to_output(all(in.rgba==float4(0.0))?uni.color:in.rgba);").count(), 2);
   assert!(shader.contains("fragmentfloat4f_solid(SolidVSOutin[[stage_in]]){returnin.rgba;}"));
   assert!(!shader.contains("constantSolidUniform&uni[[buffer(0)]]"));
}
