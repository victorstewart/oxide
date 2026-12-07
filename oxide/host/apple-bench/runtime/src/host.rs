//! Host symbols the Metal renderer imports on iOS. The benchmark has no camera,
//! diagnostics log or signpost session, so each entry reports "nothing".

#![cfg(target_os = "ios")]

use std::ffi::{c_char, c_int, c_void};

#[no_mangle]
pub extern "C" fn oxide_host_ios_log(_: *const c_char, _: usize) {}

#[no_mangle]
pub extern "C" fn oxide_host_perf_signpost_begin(_: *const c_char, _: usize) -> u64 {0}

#[no_mangle]
pub extern "C" fn oxide_host_perf_signpost_end(_: *const c_char, _: usize, _: u64) {}

#[no_mangle]
pub extern "C" fn oxide_host_power_lowpower() -> c_int {0}

#[no_mangle]
pub extern "C" fn oxide_host_thermal_state() -> c_int {0}

#[no_mangle]
pub extern "C" fn oxide_cam_start_default() {}

#[no_mangle]
pub extern "C" fn oxide_cam_stop() {}

#[no_mangle]
pub extern "C" fn oxide_cam_release_acquired(_: u32, _: u64) {}

#[no_mangle]
pub extern "C" fn oxide_cam_mark_presented_generation(_: u64) {}

#[no_mangle]
pub extern "C" fn oxide_cam_peek_latest_generation() -> u64 {0}

#[no_mangle]
pub extern "C" fn oxide_cam_peek_latest_timestamp_ns() -> u64 {0}

#[no_mangle]
pub extern "C" fn oxide_cam_acquire_latest_frame_ex(_: u64, _: *mut c_void) -> c_int {0}

#[no_mangle]
pub unsafe extern "C" fn oxide_cam_get_latest_bgra(texture: *mut *mut c_void, width: *mut i32, height: *mut i32) -> c_int
{
   unsafe
   {
      if !texture.is_null() {*texture = std::ptr::null_mut();}
      if !width.is_null() {*width = 0;}
      if !height.is_null() {*height = 0;}
   }
   0
}

#[no_mangle]
pub unsafe extern "C" fn oxide_cam_get_latest_ex(y: *mut *mut c_void, uv: *mut *mut c_void, width: *mut i32, height: *mut i32, depth: *mut i32, matrix: *mut i32, range: *mut i32, space: *mut i32) -> c_int
{
   unsafe
   {
      for slot in [y, uv] {if !slot.is_null() {*slot = std::ptr::null_mut();}}
      for value in [width, height, depth, matrix, range, space] {if !value.is_null() {*value = 0;}}
   }
   0
}
