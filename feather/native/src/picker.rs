//! The system's own "open file" window.

#[cfg(target_os = "android")] mod android;
#[cfg(target_os = "linux")] mod linux;
#[cfg(windows)] mod windows;

#[cfg(target_os = "android")]
pub use android::{
   owner,
   pick,
};
#[cfg(target_os = "linux")]
pub use linux::{
   owner,
   pick,
};
#[cfg(windows)] pub use windows::{
   owner,
   pick,
};
