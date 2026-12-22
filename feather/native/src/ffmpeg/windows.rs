use std::{
   fs::{
      self,
      File,
   },
   io,
   os::windows::{
      io::AsRawHandle,
      process::CommandExt,
   },
   path::Path,
   process::{
      Child,
      Command,
   },
   ptr,
};

use windows_sys::Win32::{
   Foundation::{
      CloseHandle,
      HANDLE,
   },
   System::{
      JobObjects::{
         AssignProcessToJobObject,
         CreateJobObjectW,
         JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
         JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
         JobObjectExtendedLimitInformation,
         SetInformationJobObject,
         TerminateJobObject,
      },
      Threading::{
         BELOW_NORMAL_PRIORITY_CLASS,
         CREATE_NO_WINDOW,
      },
   },
};

use crate::error::{
   Error,
   Result,
};

/// Gyan Doshi's essentials build, which has libx264, libwebp and libopus.
pub const URL: &str =
   "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip";
pub const SHA256: &str = "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd";
pub const FFMPEG_SHA256: &str = "ed8f66cb877087a96f5bbb40a2944f0e764f2ad8870d5cb647360d912e62bc07";
/// Who built it and how large the download is, for the user to agree to.
pub const SOURCE: &str = "github.com/GyanD";
pub const MEGABYTES: u32 = 120;
/// What the download is saved as.
pub const ARCHIVE: &str = "download.zip";
pub const FFMPEG: &str = "ffmpeg.exe";
/// Where ffmpeg writes what nobody reads.
pub const NULL_DEVICE: &str = "NUL";
/// Where the executable sits inside the archive.
const INSIDE: &str = "ffmpeg-9.1-essentials_build/bin/ffmpeg.exe";

/// Without a console flashing over Discord, and behind whatever else wants the
/// processor, like a game or a call.
pub fn command(program: &Path) -> Command {
   let mut command = Command::new(program);
   command.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
   command
}

/// A program that ends when this does, even if Discord is killed first.
pub struct Running {
   pub process: Child,
   job:         Option<Job>,
}

impl Running {
   pub fn start(command: &mut Command) -> io::Result<Self> {
      let process = command.spawn()?;
      Ok(Self {
         job: Job::holding(&process),
         process,
      })
   }

   /// Stops it and whatever it started, since some installers put a launcher
   /// in ffmpeg's place.
   pub fn kill(&mut self) {
      if let Some(job) = &self.job {
         // SAFETY: the job handle is live.
         unsafe { TerminateJobObject(job.0, 1) };
      }
      // It may have just exited on its own, which is just as good.
      let _ = self.process.kill();
   }
}

/// A job object, whose processes Windows ends with its last handle.
struct Job(HANDLE);

impl Job {
   /// None when Windows refuses, which only loses the early end.
   fn holding(process: &Child) -> Option<Self> {
      // SAFETY: both arguments may be null, for a job of our own without a
      // name.
      let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
      if job.is_null() {
         return None;
      }
      let job = Self(job);
      let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
      limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
      let size = u32::try_from(size_of_val(&limits)).ok()?;
      // SAFETY: the job is live, and `limits` is the structure this class
      // takes, of the size given.
      let limited = unsafe {
         SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size,
         )
      };
      // SAFETY: both handles are live.
      let held =
         limited != 0 && unsafe { AssignProcessToJobObject(job.0, process.as_raw_handle()) } != 0;
      held.then_some(job)
   }
}

impl Drop for Job {
   fn drop(&mut self) {
      // SAFETY: the handle is ours and closed once.
      unsafe { CloseHandle(self.0) };
   }
}

/// Puts ffmpeg from `archive` at `target`.
pub fn extract(archive: &Path, target: &Path) -> Result<()> {
   let damaged = |err| Error::Failed(format!("the archive is damaged: {err}"));
   let mut zip = zip::ZipArchive::new(File::open(archive)?).map_err(damaged)?;
   let mut entry = zip.by_name(INSIDE).map_err(damaged)?;
   // Written aside and renamed, so a half-written executable never looks
   // installed.
   let partial = target.with_extension("partial");
   io::copy(&mut entry, &mut File::create(&partial)?)?;
   fs::rename(&partial, target)?;
   Ok(())
}

#[cfg(test)]
mod tests {
   use std::{
      path::Path,
      time::{
         Duration,
         Instant,
      },
   };

   use super::{
      Running,
      command,
   };

   #[test]
   fn a_program_ends_with_its_job() {
      let mut ping = command(Path::new("ping"));
      ping
         .args(["-n", "30", "127.0.0.1"])
         .stdout(std::process::Stdio::null());
      let Running { mut process, job } = Running::start(&mut ping).expect("a program");
      let started = Instant::now();
      drop(job.expect("a job"));
      process.wait().expect("its end");
      assert!(started.elapsed() < Duration::from_secs(5));
   }
}
