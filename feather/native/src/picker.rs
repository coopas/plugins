//! The system's own "open file" window.

#[cfg(target_os = "linux")] mod linux;
#[cfg(windows)] mod windows;

#[cfg(target_os = "linux")]
pub use linux::{
   owner,
   pick,
};
#[cfg(windows)] pub use windows::{
   owner,
   pick,
};
