//! The GPUI window a renderer draws into, for the mouse, scale and focus a
//! background shader reads, and the blur behind it.

use std::{
   ffi::c_void,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use crate::shader::Uniforms;

#[repr(C)]
#[derive(Default)]
struct Point {
   x: i32,
   y: i32,
}

#[repr(C)]
#[derive(Default)]
struct Rect {
   left:   i32,
   top:    i32,
   right:  i32,
   bottom: i32,
}

#[link(name = "user32")]
unsafe extern "system" {
   fn IsWindow(hwnd: isize) -> i32;
   fn GetClientRect(hwnd: isize, rect: *mut Rect) -> i32;
   fn GetClassNameW(hwnd: isize, buf: *mut u16, max_count: i32) -> i32;
   fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
   fn GetForegroundWindow() -> isize;
   fn GetCursorPos(point: *mut Point) -> i32;
   fn ScreenToClient(hwnd: isize, point: *mut Point) -> i32;
   fn GetDpiForWindow(hwnd: isize) -> u32;
   fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
   fn GetSystemMetrics(index: i32) -> i32;
   fn GetAsyncKeyState(key: i32) -> i16;
}

#[link(name = "kernel32")]
unsafe extern "system" {
   fn GetModuleHandleW(name: *const u16) -> *mut c_void;
   fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

/// `ACCENT_POLICY`, what `SetWindowCompositionAttribute` sets the
/// composition of a window to.
#[repr(C)]
struct AccentPolicy {
   state:     u32,
   flags:     u32,
   gradient:  u32,
   animation: u32,
}

/// `WINDOWCOMPOSITIONATTRIBDATA`.
#[repr(C)]
struct CompositionData {
   attribute: u32,
   data:      *mut c_void,
   size:      usize,
}

type SetCompositionFn = unsafe extern "system" fn(isize, *mut CompositionData) -> i32;

/// Windows blurred behind, so that a theme without blur clears them.
static BLURRED: Mutex<Vec<isize>> = Mutex::new(Vec::new());
/// Whether `BLURRED` may hold any, so frames without blur skip its lock.
static ANY_BLURRED: AtomicBool = AtomicBool::new(false);

/// How long a renderer whose search found no single window keeps that
/// result before it is searched again, as its window may not be stored yet.
const RESCAN: Duration = Duration::from_secs(1);

/// A renderer and the `Zed::Window` handles found in it.
struct Scan {
   renderer: usize,
   windows:  Vec<isize>,
   at:       Instant,
}

/// Renderers searched recently.
static WINDOWS: Mutex<Vec<Scan>> = Mutex::new(Vec::new());

fn ours(hwnd: isize) -> bool {
   let mut pid = 0;
   // SAFETY: Win32 queries take any handle value and fail on stale ones.
   unsafe {
      if hwnd == 0 || IsWindow(hwnd) == 0 {
         return false;
      }
      GetWindowThreadProcessId(hwnd, &raw mut pid);
   }
   pid == std::process::id()
}

fn gpui_window(hwnd: isize) -> bool {
   if !ours(hwnd) {
      return false;
   }
   let mut class = [0u16; 32];
   // SAFETY: `class` holds 32 UTF-16 units.
   let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), 32) };
   class
      .get(..usize::try_from(len).unwrap_or(0))
      .is_some_and(|name| String::from_utf16_lossy(name) == "Zed::Window")
}

/// The render target moved past the first 4 KiB on Windows 101989.
/// Search up to the furthest known COM field, bounded even on a bad layout.
fn renderer_windows(
   renderer: usize,
   clear: &crate::locate::DirectxClear,
   valid: impl Fn(isize) -> bool,
) -> Vec<isize> {
   let end = clear.context.max(clear.target).clamp(0x1000, 0x4000);
   let mut windows = crate::read_memory(renderer, end)
      .unwrap_or_default()
      .as_chunks::<8>()
      .0
      .iter()
      .map(|word| usize::from_le_bytes(*word))
      .filter(|&word| word != 0 && word < 1 << 32)
      .map(usize::cast_signed)
      .filter(|&hwnd| valid(hwnd))
      .collect::<Vec<_>>();
   windows.sort_unstable();
   windows.dedup();
   windows
}

#[test]
fn a_window_beyond_the_first_page_belongs_to_its_renderer() {
   let clear = crate::locate::DirectxClear {
      context: 0x1568,
      target:  0x11F0,
      damage:  0xAA0,
      origin:  Some(0xA98),
   };
   let mut renderer = vec![0_usize; 0x1600 / 8];
   renderer[0x1200 / 8] = 42;
   renderer[0x1210 / 8] = 42;
   renderer[0x1540 / 8] = 17;
   renderer[0x1580 / 8] = 99;
   let handles = renderer_windows(renderer.as_ptr().addr(), &clear, |hwnd| hwnd != 17);
   assert_eq!(handles, [42]);
}

/// The `Zed::Window` handles stored in GPUI's renderer, which keeps its
/// window's for its swap chain, searched through copies of its memory. A
/// single handle is kept for good; anything else is searched again after
/// [`RESCAN`].
fn windows_in(renderer: usize) -> Vec<isize> {
   let mut known = WINDOWS.lock().unwrap_or_else(PoisonError::into_inner);
   let before = known.iter().position(|scan| scan.renderer == renderer);
   if let Some(scan) = before.and_then(|at| known.get(at))
      && scan.windows.iter().all(|&hwnd| gpui_window(hwnd))
      && (scan.windows.len() == 1 || scan.at.elapsed() < RESCAN)
   {
      return scan.windows.clone();
   }
   let Some(clear) = crate::background::FOUND.get() else {
      return Vec::new();
   };
   let windows = renderer_windows(renderer, clear, gpui_window);
   let changed = before
      .map(|at| known.remove(at))
      .is_none_or(|scan| scan.windows != windows);
   if known.len() >= 16 {
      known.remove(0);
   }
   known.push(Scan {
      renderer,
      windows: windows.clone(),
      at: Instant::now(),
   });
   drop(known);
   if changed && windows.len() != 1 {
      info!(
         "theme shader: {} window handles in renderer {renderer:#x}",
         windows.len()
      );
   }
   windows
}

/// The one `Zed::Window` `renderer` draws, when its memory names only one.
fn window_of(renderer: usize) -> Option<isize> {
   match windows_in(renderer).as_slice() {
      [hwnd] => Some(*hwnd),
      _ => None,
   }
}

/// Physical client dimensions, without the compositor's padding.
pub fn client_size(renderer: usize) -> Option<(u32, u32)> {
   let hwnd = window_of(renderer)?;
   let mut rect = Rect::default();
   // SAFETY: hwnd was validated by window_of and rect is writable.
   if unsafe { GetClientRect(hwnd, &raw mut rect) } == 0 {
      return None;
   }
   let width = u32::try_from(rect.right.checked_sub(rect.left)?).ok()?;
   let height = u32::try_from(rect.bottom.checked_sub(rect.top)?).ok()?;
   (width > 0 && height > 0).then_some((width, height))
}

/// Whether `hwnd` is a popup such as a menu or a tooltip, or a window of the
/// in-game overlay, all of which GPUI makes tool windows.
fn is_popup(hwnd: isize) -> bool {
   const GWL_EXSTYLE: i32 = -20;
   const WS_EX_TOOLWINDOW: isize = 0x80;
   // SAFETY: Win32 queries take any handle value and fail on stale ones.
   unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW != 0 }
}

/// Whether `renderer` draws a window a background goes behind, rather than
/// a popup or the in-game overlay. Only a renderer tied to one of Discord's
/// own windows takes it: the overlay's surfaces, drawn over a game, can't
/// be told apart from a window by their size, and a background there hides
/// the game.
pub fn takes_background(renderer: usize) -> bool {
   windows_in(renderer).iter().any(|&hwnd| !is_popup(hwnd))
}

/// Blurs what shows behind `renderer`'s window where the background shader is
/// transparent, or stops doing so, as `blur` says. Popups are left alone.
pub fn sync_blur(renderer: usize, blur: bool) {
   if !blur && !ANY_BLURRED.load(Ordering::Relaxed) {
      return;
   }
   let Some(hwnd) = window_of(renderer).filter(|&hwnd| !is_popup(hwnd)) else {
      return;
   };
   let mut blurred = BLURRED.lock().unwrap_or_else(PoisonError::into_inner);
   if blurred.contains(&hwnd) == blur {
      return;
   }
   if let Err(err) = set_blur(hwnd, blur) {
      static TOLD: AtomicBool = AtomicBool::new(false);
      if !TOLD.swap(true, Ordering::Relaxed) {
         warn!("theme shader: {err}, no blur behind the window");
      }
      // Left as it was, so the next frame tries again.
      return;
   }
   // SAFETY: Win32 queries take any handle value and fail on stale ones.
   blurred.retain(|&other| other != hwnd && unsafe { IsWindow(other) } != 0);
   if blur {
      blurred.push(hwnd);
   }
   ANY_BLURRED.store(!blurred.is_empty(), Ordering::Relaxed);
}

/// Turns DWM's blur behind `hwnd` on or off, through user32's undocumented
/// `SetWindowCompositionAttribute`, which GPUI uses for its own blurred
/// windows too.
fn set_blur(hwnd: isize, blur: bool) -> Result<(), String> {
   const WCA_ACCENT_POLICY: u32 = 19;
   const ACCENT_DISABLED: u32 = 0;
   const ACCENT_ENABLE_BLURBEHIND: u32 = 3;
   static SET: OnceLock<Option<SetCompositionFn>> = OnceLock::new();
   let set = SET.get_or_init(|| {
      let user32 = "user32.dll".encode_utf16().chain([0]).collect::<Vec<u16>>();
      // SAFETY: NUL-terminated names; user32 is loaded in every GUI process
      // and the export, when present, has this signature.
      unsafe {
         let module = GetModuleHandleW(user32.as_ptr());
         let entry = GetProcAddress(module, c"SetWindowCompositionAttribute".as_ptr().cast());
         (!entry.is_null()).then(|| std::mem::transmute::<*mut c_void, SetCompositionFn>(entry))
      }
   });
   let set = set.ok_or("user32 has no SetWindowCompositionAttribute")?;
   let mut policy = AccentPolicy {
      state:     if blur {
         ACCENT_ENABLE_BLURBEHIND
      } else {
         ACCENT_DISABLED
      },
      flags:     0,
      gradient:  0,
      animation: 0,
   };
   let mut data = CompositionData {
      attribute: WCA_ACCENT_POLICY,
      data:      (&raw mut policy).cast(),
      size:      size_of::<AccentPolicy>(),
   };
   // SAFETY: `data` points at a live policy of the size it gives, and the
   // call fails on a stale handle.
   if unsafe { set(hwnd, &raw mut data) } == 0 {
      return Err(format!("SetWindowCompositionAttribute failed on {hwnd:#x}"));
   }
   Ok(())
}

/// The foreground window when it belongs to Discord.
pub fn focused() -> Option<isize> {
   // SAFETY: no preconditions.
   let hwnd = unsafe { GetForegroundWindow() };
   ours(hwnd).then_some(hwnd)
}

/// This frame's `sunbird` uniforms for a `width` x `height` target.
#[expect(
   clippy::cast_precision_loss,
   reason = "pixel sizes, cursor positions and DPI are far below 2^24"
)]
pub fn uniforms(renderer: usize, width: u32, height: u32, time: f32) -> Uniforms {
   let foreground = focused();
   let window = window_of(renderer).or(foreground);
   let mut uniforms = Uniforms {
      resolution: [width as f32, height as f32],
      mouse: [width as f32 / 2.0, height as f32 / 2.0],
      time,
      scale: 1.0,
      discord: crate::events::signals(),
      date: crate::clock::date(),
      audio: crate::audio::levels(),
      param: crate::params::block(),
      ..Uniforms::default()
   };
   let Some(hwnd) = window else {
      return uniforms;
   };
   let mut cursor = Point::default();
   // SAFETY: `cursor` is writable and `hwnd` was checked as a live window;
   // both calls fail harmlessly if it went away since.
   unsafe {
      if GetCursorPos(&raw mut cursor) != 0 && ScreenToClient(hwnd, &raw mut cursor) != 0 {
         uniforms.mouse = [cursor.x as f32, cursor.y as f32];
      }
      let dpi = GetDpiForWindow(hwnd);
      if dpi > 0 {
         uniforms.scale = dpi as f32 / 96.0;
      }
   }
   let has_focus = foreground == Some(hwnd);
   uniforms.focused = f32::from(u8::from(has_focus));
   uniforms.mouse_down = f32::from(u8::from(has_focus && primary_held()));
   uniforms
}

/// Whether the primary mouse button is down, swapped buttons counted.
fn primary_held() -> bool {
   const SM_SWAPBUTTON: i32 = 23;
   const VK_LBUTTON: i32 = 1;
   const VK_RBUTTON: i32 = 2;
   // SAFETY: no preconditions.
   let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
   // SAFETY: no preconditions.
   unsafe { GetAsyncKeyState(if swapped { VK_RBUTTON } else { VK_LBUTTON }) < 0 }
}

/// Takes the blur off every window it was put behind, for unloading.
pub fn unblur_all() {
   let blurred = std::mem::take(&mut *BLURRED.lock().unwrap_or_else(PoisonError::into_inner));
   ANY_BLURRED.store(false, Ordering::Relaxed);
   for hwnd in blurred {
      // SAFETY: Win32 queries take any handle value and fail on stale ones.
      if unsafe { IsWindow(hwnd) } != 0
         && let Err(err) = set_blur(hwnd, false)
      {
         warn!("theme shader: {err}, the blur stays behind {hwnd:#x}");
      }
   }
}
