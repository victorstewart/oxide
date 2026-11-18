fn main()
{
   if std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() != "macos"
   {
      return;
   }

   println!("cargo:rerun-if-changed=src/app.m");
   println!("cargo:rerun-if-changed=src/tile_control.m");
   let mut build = cc::Build::new();
   build.file("src/app.m").file("src/tile_control.m").flag("-fobjc-arc");
   build.compile("oxide_macos_comparison_host");
   for framework in ["AppKit", "QuartzCore", "Metal", "CoreGraphics", "Foundation", "ImageIO"]
   {
      println!("cargo:rustc-link-lib=framework={framework}");
   }
   println!("cargo:rustc-link-lib=objc");
}
