//! feather's native half: picks a file outside the 25 MiB limit of command
//! attachments, shrinks it with ffmpeg or zip, and uploads it to the address
//! Discord hands the plugin, all on threads of its own. The plugin polls
//! `status` and talks to Discord.

#![cfg(any(test, windows, target_os = "linux"))]

mod budget;
#[cfg(any(windows, target_os = "linux"))] mod dirs;
#[cfg(any(windows, target_os = "linux"))] mod error;
mod estimate;
#[cfg(any(windows, target_os = "linux"))] mod ffmpeg;
#[cfg(any(windows, target_os = "linux"))] mod http;
#[cfg(any(windows, target_os = "linux"))] mod job;
mod media;
mod mp4;
#[cfg(any(windows, target_os = "linux"))] mod picker;
#[cfg(any(windows, target_os = "linux"))] mod priority;
#[cfg(any(windows, target_os = "linux"))] mod strategy;

#[cfg(any(windows, target_os = "linux"))]
pub use exports::*;

#[cfg(any(windows, target_os = "linux"))]
mod exports {
   use std::{
      ffi::c_void,
      panic::{
         AssertUnwindSafe,
         catch_unwind,
      },
      slice,
   };

   use serde::Deserialize;

   use crate::{
      budget,
      job,
      picker,
      strategy::Encoder,
   };

   /// The [`Api`] version this library reads.
   const ABI_VERSION: u32 = 1;

   /// The prefix of `phoenix_runtime::native::Api` through the last field we
   /// use.
   #[repr(C)]
   pub struct Api {
      pub version: u32,
   }

   pub type Reply = unsafe extern "C" fn(slot: *mut c_void, bytes: *const u8, len: usize);

   #[derive(Deserialize)]
   struct Compress {
      /// The upload limit in bytes.
      limit: u64,
      /// What a video is encoded in.
      codec: Codec,
      /// Whether the graphics card encodes it.
      gpu:   bool,
   }

   #[derive(Clone, Copy, Deserialize)]
   #[serde(rename_all = "lowercase")]
   enum Codec {
      H264,
      H265,
      Av1,
   }

   impl From<Codec> for budget::Codec {
      fn from(codec: Codec) -> Self {
         match codec {
            Codec::H264 => Self::H264,
            Codec::H265 => Self::H265,
            Codec::Av1 => Self::Av1,
         }
      }
   }

   #[derive(Deserialize)]
   struct Upload {
      /// One address for each ready file, in their order.
      urls: Vec<String>,
   }

   /// # Safety
   ///
   /// `api` is null or points to Sunbird's versioned table for this call.
   #[unsafe(no_mangle)]
   pub unsafe extern "C" fn sunbird_native_init(api: *const Api) -> i32 {
      if api.is_null() {
         return -2;
      }
      // SAFETY: every host table begins with the version.
      if unsafe { (*api).version } != ABI_VERSION {
         return -3;
      }
      // A reload while a job runs stops it, and its leftovers go once it has.
      let _ = catch_unwind(|| {
         job::cancel();
         let _ = job::reset();
      });
      0
   }

   /// Stops a running job when the plugin goes away, so ffmpeg doesn't keep
   /// encoding for nobody.
   #[unsafe(no_mangle)]
   pub extern "C" fn sunbird_native_unload() {
      job::cancel();
   }

   /// Starts a job: `{"limit": bytes, "codec": "h264", "gpu": false}`, the
   /// upload limit and how to encode a video. Replies only when it refuses,
   /// with why.
   ///
   /// # Safety
   ///
   /// `arg`, `len`, `reply` and `slot` are the ones Sunbird passed.
   #[unsafe(no_mangle)]
   pub unsafe extern "C" fn compress(arg: *const u8, len: usize, reply: Reply, slot: *mut c_void) {
      // SAFETY: forwarded as Sunbird passed them.
      unsafe {
         answer(arg, len, reply, slot, |arg| {
            let request: Compress = parse(arg)?;
            let encoder = Encoder {
               codec: request.codec.into(),
               gpu:   request.gpu,
            };
            job::compress(request.limit, encoder, picker::owner()).map_err(str::to_owned)
         });
      }
   }

   /// Downloads ffmpeg for the picked file, once the user agreed to it. Replies
   /// only when it refuses, with why.
   ///
   /// # Safety
   ///
   /// `arg`, `len`, `reply` and `slot` are the ones Sunbird passed.
   #[unsafe(no_mangle)]
   pub unsafe extern "C" fn install(arg: *const u8, len: usize, reply: Reply, slot: *mut c_void) {
      // SAFETY: forwarded as Sunbird passed them.
      unsafe {
         answer(arg, len, reply, slot, |_| {
            job::install().map_err(str::to_owned)
         });
      }
   }

   /// Uploads the ready files: `{"urls": [address]}`. Replies only when it
   /// refuses, with why.
   ///
   /// # Safety
   ///
   /// `arg`, `len`, `reply` and `slot` are the ones Sunbird passed.
   #[unsafe(no_mangle)]
   pub unsafe extern "C" fn upload(arg: *const u8, len: usize, reply: Reply, slot: *mut c_void) {
      // SAFETY: forwarded as Sunbird passed them.
      unsafe {
         answer(arg, len, reply, slot, |arg| {
            let request: Upload = parse(arg)?;
            job::upload(request.urls).map_err(str::to_owned)
         });
      }
   }

   /// Replies with the job's status as JSON.
   ///
   /// # Safety
   ///
   /// `reply` and `slot` are the ones Sunbird passed.
   #[unsafe(no_mangle)]
   pub unsafe extern "C" fn status(_arg: *const u8, _len: usize, reply: Reply, slot: *mut c_void) {
      let _ = catch_unwind(|| {
         if let Ok(json) = serde_json::to_vec(&job::status()) {
            // SAFETY: Sunbird copies the reply before returning.
            unsafe { reply(slot, json.as_ptr(), json.len()) };
         }
      });
   }

   /// Stops the running step at its next checkpoint.
   #[unsafe(no_mangle)]
   pub extern "C" fn cancel(_arg: *const u8, _len: usize, _reply: Reply, _slot: *mut c_void) {
      job::cancel();
   }

   /// Forgets a finished job and deletes its compressed copy. Replies only when
   /// it refuses, with why.
   ///
   /// # Safety
   ///
   /// `reply` and `slot` are the ones Sunbird passed.
   #[unsafe(no_mangle)]
   pub unsafe extern "C" fn reset(arg: *const u8, len: usize, reply: Reply, slot: *mut c_void) {
      // SAFETY: forwarded as Sunbird passed them.
      unsafe {
         answer(arg, len, reply, slot, |_| {
            job::reset().map_err(str::to_owned)
         });
      };
   }

   fn parse<'a, T: Deserialize<'a>>(arg: &'a [u8]) -> Result<T, String> {
      serde_json::from_slice(arg).map_err(|err| format!("bad request: {err}"))
   }

   /// Runs `work` on the argument and replies with its error, if any.
   ///
   /// # Safety
   ///
   /// `arg` points to `len` readable bytes, and `reply` and `slot` are the ones
   /// Sunbird passed.
   unsafe fn answer(
      arg: *const u8,
      len: usize,
      reply: Reply,
      slot: *mut c_void,
      work: impl FnOnce(&[u8]) -> Result<(), String>,
   ) {
      let arg = if arg.is_null() {
         &[][..]
      } else {
         // SAFETY: Sunbird passes `len` readable bytes that outlive the call.
         unsafe { slice::from_raw_parts(arg, len) }
      };
      let refused = catch_unwind(AssertUnwindSafe(|| work(arg)))
         .unwrap_or_else(|_| Err("feather's native library panicked".to_owned()))
         .err();
      if let Some(why) = refused {
         // SAFETY: Sunbird copies the reply before returning.
         unsafe { reply(slot, why.as_ptr(), why.len()) };
      }
   }
}

/// `text` as NUL-terminated UTF-16, for Windows calls.
#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
   text.encode_utf16().chain(std::iter::once(0)).collect()
}
