//! The one job at a time: picking, compressing and uploading a file. Each step
//! runs on a thread of its own, since a native call blocks every plugin until
//! it returns, and the plugin polls [`status`].

use std::{
   fs,
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   thread,
};

use serde::Serialize;

use crate::{
   budget,
   dirs,
   error::{
      Error,
      Result,
   },
   http,
   media::Kind,
   picker,
   strategy,
};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
   Idle,
   Picking,
   /// Downloading ffmpeg, the first time a job needs it.
   Preparing,
   Compressing,
   Ready,
   Uploading,
   Uploaded,
   Failed,
   Cancelled,
}

impl Phase {
   const fn busy(self) -> bool {
      matches!(
         self,
         Self::Picking | Self::Preparing | Self::Compressing | Self::Uploading
      )
   }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
   TooLarge,
   Error,
}

/// The file to send, once one is ready.
#[derive(Clone, Serialize)]
pub struct File {
   name:       String,
   size:       u64,
   compressed: bool,
}

#[derive(Clone, Serialize)]
pub struct Status {
   phase:    Phase,
   /// From 0 to 1, within the phase.
   progress: f32,
   #[serde(skip_serializing_if = "Option::is_none")]
   file:     Option<File>,
   #[serde(skip_serializing_if = "Option::is_none")]
   reason:   Option<Reason>,
   #[serde(skip_serializing_if = "Option::is_none")]
   detail:   Option<String>,
}

impl Status {
   const IDLE: Self = Self {
      phase:    Phase::Idle,
      progress: 0.0,
      file:     None,
      reason:   None,
      detail:   None,
   };
}

struct Job {
   status: Status,
   /// The file to upload: the picked one when it already fits, else the
   /// compressed copy.
   output: Option<PathBuf>,
}

static JOB: Mutex<Job> = Mutex::new(Job {
   status: Status::IDLE,
   output: None,
});
static CANCEL: AtomicBool = AtomicBool::new(false);

fn job() -> MutexGuard<'static, Job> {
   JOB.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn status() -> Status {
   job().status.clone()
}

pub fn cancel() {
   CANCEL.store(true, Ordering::Relaxed);
}

pub fn cancelled() -> Result<()> {
   if CANCEL.load(Ordering::Relaxed) {
      return Err(Error::Cancelled);
   }
   Ok(())
}

/// Moves the running job to `phase`.
pub fn enter(phase: Phase) {
   let status = &mut job().status;
   status.phase = phase;
   status.progress = 0.0;
}

pub fn report(progress: f64) {
   #[expect(
      clippy::cast_possible_truncation,
      reason = "a fraction for a progress bar"
   )]
   let progress = progress.clamp(0.0, 1.0) as f32;
   job().status.progress = progress;
}

/// Lets a picked file go and forgets the job.
pub fn reset() -> Result<(), &'static str> {
   let mut job = job();
   if job.status.phase.busy() {
      return Err("the last file is still stopping, try again in a moment");
   }
   job.status = Status::IDLE;
   job.output = None;
   drop(job);
   // Nothing in it is worth keeping, and a missing folder is the goal.
   let _ = dirs::scratch().map(fs::remove_dir_all);
   Ok(())
}

/// Asks for a file, over the window `owner` when it is set, and makes it fit
/// an upload limit of `limit` bytes.
pub fn compress(limit: u64, owner: usize) -> Result<(), &'static str> {
   reset()?;
   begin(Phase::Picking, move || {
      let (path, file) = prepare(limit, owner)?;
      let mut job = job();
      job.output = Some(path);
      job.status.file = Some(file);
      drop(job);
      Ok(Phase::Ready)
   });
   Ok(())
}

/// Sends the ready file to `url`, Discord's signed upload address.
pub fn upload(url: String) -> Result<(), &'static str> {
   let path = {
      let job = job();
      if job.status.phase != Phase::Ready {
         return Err("no file is ready");
      }
      job.output.clone().ok_or("no file is ready")?
   };
   begin(Phase::Uploading, move || {
      http::upload(&url, &path)?;
      Ok(Phase::Uploaded)
   });
   Ok(())
}

fn begin(phase: Phase, work: impl FnOnce() -> Result<Phase> + Send + 'static) {
   CANCEL.store(false, Ordering::Relaxed);
   enter(phase);
   // A panic here would otherwise leave the phase busy for good, and every
   // later job refused.
   let spawned = thread::Builder::new()
      .name("feather".to_owned())
      .spawn(move || {
         let result = catch_unwind(AssertUnwindSafe(work))
            .unwrap_or_else(|_| Err(Error::Failed("feather's worker panicked".to_owned())));
         finish(result);
      });
   if let Err(err) = spawned {
      finish(Err(err.into()));
   }
}

fn finish(result: Result<Phase>) {
   let status = &mut job().status;
   status.progress = 1.0;
   match result {
      Ok(phase) => status.phase = phase,
      Err(Error::Cancelled) => status.phase = Phase::Cancelled,
      Err(err) => {
         status.phase = Phase::Failed;
         status.reason = Some(match err {
            Error::TooLarge => Reason::TooLarge,
            _ => Reason::Error,
         });
         status.detail = Some(err.to_string());
      },
   }
}

fn prepare(limit: u64, owner: usize) -> Result<(PathBuf, File)> {
   let input = picker::pick(owner)?.ok_or(Error::Cancelled)?;
   let name = file_name(&input);
   let size = fs::metadata(&input)?.len();
   if size == 0 {
      return Err(Error::Failed("the file is empty".to_owned()));
   }
   if size <= limit {
      return Ok((input, File {
         name,
         size,
         compressed: false,
      }));
   }
   let kind = Kind::of(&input);
   let dir = dirs::scratch()?;
   fs::create_dir_all(&dir)?;
   let output = strategy::compress(
      kind,
      &input,
      &dir.join(kind.output_name(&name)),
      budget::target(limit),
   )?;
   Ok((output.clone(), File {
      name:       file_name(&output),
      size:       fs::metadata(&output)?.len(),
      compressed: true,
   }))
}

fn file_name(path: &Path) -> String {
   path.file_name().map_or_else(
      || "file".to_owned(),
      |name| name.to_string_lossy().into_owned(),
   )
}
