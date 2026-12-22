//! The system's own "open file" window.

#[cfg(windows)] mod windows;

#[cfg(windows)] pub use windows::{
   owner,
   pick,
};
