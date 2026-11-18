//! Matched foreground AppKit/Core Animation control for the opaque-tile path.

use std::env;

unsafe extern "C"
{
   fn tile_control_main() -> i32;
}

pub(super) fn run() -> i32
{
   let mode = env::var("OXIDE_MAC_TILE_MODE").unwrap_or_default();
   if !matches!(mode.as_str(), "oxide" | "ca")
   {
      eprintln!("OXIDE_MAC_TILE_MODE must be oxide or ca");
      return 2;
   }
   unsafe {tile_control_main()}
}
