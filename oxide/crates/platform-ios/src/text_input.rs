//! Copied snapshots for the iOS text responder. Coordinates are absolute in drawing units.

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OxideTextRect
{
   pub x: f32,
   pub y: f32,
   pub w: f32,
   pub h: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OxideTextStop
{
   pub utf16: usize,
   pub x: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OxideTextLine
{
   pub rect: OxideTextRect,
   /// Half-open range into the field's stops.
   pub start: usize,
   pub end: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct OxideTextField
{
   pub id: u32,
   /// Plain, password, one-time code, username.
   pub content_type: i32,
   /// Default, number pad, alphabet.
   pub keyboard_type: i32,
   pub secure: bool,
   pub rect: OxideTextRect,
   /// UTF-8 bytes. Secure fields supply only bullets.
   pub text: *const u8,
   pub text_len: usize,
   pub selection_start: usize,
   pub selection_end: usize,
   /// All text offsets count UTF-16 units. Use usize::MAX for an absent mark.
   pub marked_start: usize,
   pub marked_end: usize,
   pub lines: *const OxideTextLine,
   pub line_count: usize,
   pub stops: *const OxideTextStop,
   pub stop_count: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OxideTextCallbacks
{
   pub replace: unsafe extern "C" fn(u32, usize, usize, *const u8, usize) -> bool,
   /// Selection relative to the new marked string.
   pub mark: unsafe extern "C" fn(u32, usize, usize, *const u8, usize) -> bool,
   pub select: unsafe extern "C" fn(u32, usize, usize) -> bool,
   pub focus: unsafe extern "C" fn(u32) -> bool,
}

#[cfg(target_os = "ios")]
extern "C"
{
   pub fn oxide_text_input_attach(container: *mut std::ffi::c_void, metal: *mut std::ffi::c_void, callbacks: *const OxideTextCallbacks);
   pub fn oxide_text_input_update(fields: *const OxideTextField, count: usize, focused: u32, width: f32, height: f32);
   pub fn oxide_text_input_show();
   pub fn oxide_text_input_hide();
   pub fn oxide_text_input_active() -> bool;
}
