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
   time::Instant,
};

use serde::Serialize;

use crate::{
   budget::{
      self,
      Codec,
   },
   dirs,
   error::{
      Error,
      Result,
   },
   estimate,
   ffmpeg::{
      self,
      Tools,
   },
   http,
   media::Kind,
   picker,
   strategy::{
      self,
      Encoder,
      Split,
   },
};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
   Idle,
   Picking,
   /// Copying the picked file, which Android gives no path to.
   #[cfg_attr(
      not(target_os = "android"),
      expect(dead_code, reason = "Android's alone")
   )]
   Opening,
   /// Waiting for the user to agree to download ffmpeg.
   Asking,
   /// Downloading ffmpeg.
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
         Self::Picking | Self::Opening | Self::Preparing | Self::Compressing | Self::Uploading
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
   /// The size of the picked file.
   original:   u64,
   /// The files to send in place of one, when it had to be split.
   #[serde(skip_serializing_if = "Vec::is_empty")]
   parts:      Vec<Part>,
   #[serde(skip_serializing_if = "Option::is_none")]
   split:      Option<Split>,
   /// What a video was encoded with.
   #[serde(skip_serializing_if = "Option::is_none")]
   encoder:    Option<Used>,
   compressed: bool,
   /// The shorter side of a video, before and after.
   #[serde(skip_serializing_if = "Option::is_none")]
   sides:      Option<(u32, u32)>,
   /// Whether it lost enough quality to notice.
   rough:      bool,
}

/// The encoder a video went through, which isn't always the wanted one.
#[derive(Clone, Copy, Serialize)]
pub struct Used {
   codec: &'static str,
   gpu:   bool,
}

impl From<Encoder> for Used {
   fn from(encoder: Encoder) -> Self {
      Self {
         codec: match encoder.codec {
            Codec::H264 => "h264",
            Codec::H265 => "h265",
            Codec::Av1 => "av1",
         },
         gpu:   encoder.gpu,
      }
   }
}

/// One of the files a split one became.
#[derive(Clone, Serialize)]
pub struct Part {
   name: String,
   size: u64,
}

/// The ffmpeg that would be downloaded.
#[derive(Clone, Copy, Serialize)]
pub struct Download {
   source:    &'static str,
   megabytes: u32,
}

#[derive(Clone, Serialize)]
pub struct Status {
   phase:        Phase,
   /// From 0 to 1, within the try.
   progress:     f32,
   /// Counts from 1 within the phase, up each time a result was too large.
   attempt:      u32,
   #[serde(skip_serializing_if = "Option::is_none")]
   seconds_left: Option<u32>,
   /// What the picked file is called.
   #[serde(skip_serializing_if = "Option::is_none")]
   name:         Option<String>,
   #[serde(skip_serializing_if = "Option::is_none")]
   download:     Option<Download>,
   #[serde(skip_serializing_if = "Option::is_none")]
   file:         Option<File>,
   #[serde(skip_serializing_if = "Option::is_none")]
   reason:       Option<Reason>,
   #[serde(skip_serializing_if = "Option::is_none")]
   detail:       Option<String>,
}

impl Status {
   const IDLE: Self = Self {
      phase:        Phase::Idle,
      progress:     0.0,
      attempt:      1,
      seconds_left: None,
      name:         None,
      download:     None,
      file:         None,
      reason:       None,
      detail:       None,
   };
}

/// The file the user picked, too large to send as it is.
#[derive(Clone)]
struct Picked {
   path:    PathBuf,
   encoder: Encoder,
   name:    String,
   size:    u64,
   kind:    Kind,
   /// The most bytes it may come out at.
   target:  u64,
}

struct Job {
   status: Status,
   /// When the current try started.
   since:  Option<Instant>,
   /// Kept while the user decides about ffmpeg.
   picked: Option<Picked>,
   /// The files to upload: the picked one when it already fits, else the
   /// compressed copy or its parts.
   output: Vec<PathBuf>,
}

static JOB: Mutex<Job> = Mutex::new(Job {
   status: Status::IDLE,
   since:  None,
   picked: None,
   output: Vec::new(),
});
static CANCEL: AtomicBool = AtomicBool::new(false);

fn job() -> MutexGuard<'static, Job> {
   JOB.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn status() -> Status {
   let job = job();
   let mut status = job.status.clone();
   if status.phase.busy() {
      status.seconds_left = job
         .since
         .and_then(|since| estimate::seconds_left(since.elapsed(), status.progress.into()));
   }
   status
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
   let mut job = job();
   job.status.phase = phase;
   job.status.progress = 0.0;
   job.status.attempt = 1;
   job.since = Some(Instant::now());
}

/// Starts over, after a result that came out too large or a part that is sent.
pub fn next_try() {
   let mut job = job();
   job.status.progress = 0.0;
   job.status.attempt += 1;
   job.since = Some(Instant::now());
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
   job.output = Vec::new();
   job.picked = None;
   drop(job);
   // Nothing in it is worth keeping, and a missing folder is the goal.
   let _ = dirs::scratch().map(fs::remove_dir_all);
   Ok(())
}

/// Asks for a file, over the window `owner` when it is set, and makes it fit
/// an upload limit of `limit` bytes, a video with `encoder`.
pub fn compress(limit: u64, encoder: Encoder, owner: usize) -> Result<(), &'static str> {
   reset()?;
   begin(Phase::Picking, move || start(limit, encoder, owner));
   Ok(())
}

/// Downloads ffmpeg for the picked file and goes on with it.
pub fn install() -> Result<(), &'static str> {
   let picked = {
      let mut job = job();
      if job.status.phase != Phase::Asking {
         return Err("nothing waits for ffmpeg");
      }
      job.picked.take().ok_or("no file is picked")?
   };
   begin(Phase::Preparing, move || {
      let tools = Tools::install()?;
      enter(Phase::Compressing);
      shrink(&picked, Some(&tools))
   });
   Ok(())
}

/// Sends each ready file to the one of `urls` in its place, Discord's signed
/// upload addresses.
pub fn upload(urls: Vec<String>) -> Result<(), &'static str> {
   let paths = {
      let job = job();
      if job.status.phase != Phase::Ready {
         return Err("no file is ready");
      }
      job.output.clone()
   };
   if paths.is_empty() || paths.len() != urls.len() {
      return Err("every file needs one upload address");
   }
   begin(Phase::Uploading, move || {
      for (at, (url, path)) in urls.iter().zip(&paths).enumerate() {
         if at > 0 {
            next_try();
         }
         http::upload(url, path)?;
      }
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

fn start(limit: u64, encoder: Encoder, owner: usize) -> Result<Phase> {
   let path = picker::pick(owner)?.ok_or(Error::Cancelled)?;
   let name = file_name(&path);
   let size = fs::metadata(&path)?.len();
   if size == 0 {
      return Err(Error::Failed("the file is empty".to_owned()));
   }
   job().status.name = Some(name.clone());
   if size <= limit {
      return Ok(ready(vec![path], File {
         name,
         size,
         original: size,
         parts: Vec::new(),
         split: None,
         encoder: None,
         compressed: false,
         sides: None,
         rough: false,
      }));
   }
   enter(Phase::Compressing);
   let picked = Picked {
      kind: Kind::of(&path),
      target: budget::target(limit),
      path,
      encoder,
      name,
      size,
   };
   if picked.kind == Kind::Other {
      return shrink(&picked, None);
   }
   if matches!(picked.kind, Kind::Video | Kind::Audio) {
      strategy::check_length(picked.kind, &picked.path, picked.target)?;
   }
   if let Some(tools) = Tools::find() {
      return shrink(&picked, Some(&tools));
   }
   let mut job = job();
   job.picked = Some(picked);
   job.status.download = Some(Download {
      source:    ffmpeg::SOURCE,
      megabytes: ffmpeg::MEGABYTES,
   });
   Ok(Phase::Asking)
}

fn shrink(picked: &Picked, tools: Option<&Tools>) -> Result<Phase> {
   let dir = dirs::scratch()?;
   fs::create_dir_all(&dir)?;
   let output = dir.join(picked.kind.output_name(&picked.name));
   let made = strategy::compress(
      tools,
      picked.kind,
      &picked.path,
      &output,
      picked.target,
      picked.encoder,
   )?;
   let mut paths = vec![made.path];
   let split = made.rest.map(|(rest, split)| {
      paths.extend(rest);
      split
   });
   let mut parts = paths
      .iter()
      .map(|path| {
         Ok(Part {
            name: file_name(path),
            size: fs::metadata(path)?.len(),
         })
      })
      .collect::<Result<Vec<_>>>()?;
   let size = parts.iter().map(|part| part.size).sum();
   let name = if split.is_some() {
      picked.name.clone()
   } else {
      parts.remove(0).name
   };
   let file = File {
      name,
      size,
      original: picked.size,
      parts,
      split,
      encoder: made.encoder.map(Used::from),
      compressed: true,
      sides: made.sides,
      rough: made.rough,
   };
   Ok(ready(paths, file))
}

fn ready(paths: Vec<PathBuf>, file: File) -> Phase {
   let mut job = job();
   job.output = paths;
   job.status.file = Some(file);
   Phase::Ready
}

fn file_name(path: &Path) -> String {
   path.file_name().map_or_else(
      || "file".to_owned(),
      |name| name.to_string_lossy().into_owned(),
   )
}
