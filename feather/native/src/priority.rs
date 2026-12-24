//! Puts the calling thread behind whatever else wants the processor, for
//! compression that runs inside Discord itself.

#[cfg(windows)]
pub fn step_back() {
   use windows_sys::Win32::System::Threading::{
      GetCurrentThread,
      SetThreadPriority,
      THREAD_PRIORITY_BELOW_NORMAL,
   };

   // SAFETY: the pseudo handle always names the calling thread. Failing only
   // leaves the priority as it was.
   unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn step_back() {
   // SAFETY: takes no pointers, and 0 names the calling thread here.
   // Failing only leaves the priority as it was.
   unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 10) };
}
