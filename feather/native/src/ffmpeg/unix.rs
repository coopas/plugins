//! How ffmpeg runs on Linux and Android.

use std::{
   io,
   os::unix::process::CommandExt,
   process::{
      Child,
      Command,
   },
};

/// How far ffmpeg steps back for a game or a call, out of 19.
const NICENESS: libc::c_int = 10;

/// Puts `command` behind whatever else wants the processor, and ends it once
/// Discord is gone.
pub fn follow_discord(command: &mut Command) {
   // SAFETY: both calls are plain system calls, safe between fork and exec, and
   // take no pointers. Neither failing is worth stopping for.
   unsafe {
      command.pre_exec(|| {
         libc::nice(NICENESS);
         libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
         Ok(())
      });
   }
}

/// A program that ends when the thread that started it does.
pub struct Running {
   pub process: Child,
}

impl Running {
   pub fn start(command: &mut Command) -> io::Result<Self> {
      command.spawn().map(|process| Self { process })
   }

   pub fn kill(&mut self) {
      // It may have just exited on its own, which is just as good.
      let _ = self.process.kill();
   }
}
