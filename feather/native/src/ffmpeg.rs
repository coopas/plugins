//! ffmpeg: the pinned build for each system, downloaded once the user agrees
//! and checked against its SHA-256, or a recent enough one already installed.

mod info;
#[cfg_attr(windows, path = "ffmpeg/windows.rs")]
#[cfg_attr(target_os = "linux", path = "ffmpeg/linux.rs")]
#[cfg_attr(target_os = "android", path = "ffmpeg/android.rs")]
mod system;
#[cfg(any(target_os = "linux", target_os = "android"))]
mod unix;

use std::{
   cell::Cell,
   env,
   ffi::{
      OsStr,
      OsString,
   },
   fmt::Write as _,
   fs::{
      self,
      File,
   },
   io::{
      self,
      BufRead,
      BufReader,
      Read,
   },
   path::{
      Path,
      PathBuf,
   },
   process::Stdio,
   thread,
};

pub use info::{
   Probe,
   Video,
};
use sha2::{
   Digest,
   Sha256,
};
pub use system::{
   MEGABYTES,
   NULL_DEVICE,
   SOURCE,
};

use crate::{
   dirs,
   error::{
      Error,
      Result,
   },
   http,
   job,
};

/// What the folder of every build starts with, ahead of its hash.
const FOLDER: &str = "ffmpeg-";
/// Versions before this can't read animated `WebP`.
const OLDEST: u32 = 9;
/// What a build must be able to write.
const ENCODERS: [&str; 5] = ["libx264", "aac", "libopus", "libwebp", "libwebp_anim"];
/// The containers of the files feather takes. The rest stays shut: a playlist
/// named `.mp4` could otherwise have ffmpeg open other files.
const FORMATS: &str = "mov,matroska,webm,avi,asf,flv,mpeg,mpegts,mpegvideo,ogg,mp3,wav,w64,flac,\
                       aac,aiff,gif,apng,image2,png_pipe,jpeg_pipe,webp,webp_pipe,webp_anim,\
                       bmp_pipe,tiff_pipe";

pub struct Tools {
   ffmpeg: PathBuf,
}

impl Tools {
   /// ffmpeg if it is here already: feather's own, else the system's.
   pub fn find() -> Option<Self> {
      let own = folder().ok()?.join(system::FFMPEG);
      if hash(&own).is_ok_and(|hash| hash == system::FFMPEG_SHA256) {
         return Some(Self { ffmpeg: own });
      }
      candidates(&env::var_os("PATH")?)
         .map(|ffmpeg| Self { ffmpeg })
         .find(Self::suits)
   }

   /// Downloads feather's own ffmpeg, in place of any older one.
   pub fn install() -> Result<Self> {
      let dir = folder()?;
      fs::create_dir_all(&dir)?;
      let ffmpeg = dir.join(system::FFMPEG);
      let archive = dir.join(system::ARCHIVE);
      let installed = http::download(system::URL, &archive)
         .and_then(|()| verify(&archive, system::SHA256))
         .and_then(|()| system::extract(&archive, &ffmpeg))
         .and_then(|()| verify(&ffmpeg, system::FFMPEG_SHA256));
      // The archive is only a step on the way, kept neither on success nor
      // failure.
      let _ = fs::remove_file(&archive);
      installed.map_err(|err| {
         match err {
            Error::Cancelled => err,
            _ => {
               Error::Failed(format!(
                  "ffmpeg couldn't be downloaded ({err}). Installing ffmpeg {OLDEST} or newer \
                   yourself works too"
               ))
            },
         }
      })?;
      remove_older(&dir);
      Ok(Self { ffmpeg })
   }

   /// Whether this is an ffmpeg feather can work with.
   fn suits(&self) -> bool {
      let says = |arg| {
         system::command(&self.ffmpeg)
            .args(["-hide_banner", arg])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .unwrap_or_default()
      };
      info::version(&says("-version")).is_some_and(|version| version >= OLDEST)
         && info::encodes(&says("-encoders"), &ENCODERS)
   }

   pub fn probe(&self, input: &Path) -> Result<Probe> {
      let output = system::command(&self.ffmpeg)
         .arg("-hide_banner")
         .args(source(input))
         .stdin(Stdio::null())
         .output()?;
      // Without an output it always fails, after saying what the input is.
      let text = String::from_utf8_lossy(&output.stderr);
      let mut probe = info::probe(&text)
         .ok_or_else(|| Error::Failed(format!("ffmpeg can't read it: {}", info::reason(&text))))?;
      if probe.seconds.is_none() && (probe.video.is_some() || probe.has_audio) {
         probe.seconds = self.measure(input)?;
      }
      Ok(probe)
   }

   /// How long `input` plays, read off a pass that copies its streams to
   /// nowhere, for recordings whose container never says (from a browser or a
   /// live stream). Quick, since nothing is decoded.
   fn measure(&self, input: &Path) -> Result<Option<f64>> {
      let end = Cell::new(0.0_f64);
      let mut args = source(input);
      args.extend(
         [
            "-map",
            "0:v:0?",
            "-map",
            "0:a:0?",
            "-c",
            "copy",
            "-f",
            "null",
            NULL_DEVICE,
         ]
         .map(OsString::from),
      );
      self.run(args, |at| end.set(end.get().max(at)))?;
      Ok(Some(end.get()).filter(|seconds| *seconds > 0.0))
   }

   /// Whether a picture has more than one frame.
   pub fn animated(&self, input: &Path) -> Result<bool> {
      let mut args = source(input);
      args.extend(
         [
            "-map",
            "0:v:0",
            "-c",
            "copy",
            "-frames:v",
            "2",
            "-f",
            "null",
            NULL_DEVICE,
         ]
         .map(OsString::from),
      );
      Ok(self.run(args, |_| {})? > 1)
   }

   /// Runs ffmpeg with `args`, passing `at` how many seconds of media it has
   /// written so far, and stopping it when the job is cancelled. Returns how
   /// many frames it wrote.
   pub fn run<I, S>(&self, args: I, at: impl Fn(f64)) -> Result<u64>
   where
      I: IntoIterator<Item = S>,
      S: AsRef<OsStr>,
   {
      let mut command = system::command(&self.ffmpeg);
      command
         .args([
            "-hide_banner",
            "-nostdin",
            "-nostats",
            "-loglevel",
            "error",
            "-y",
            "-progress",
            "pipe:1",
         ])
         .args(args)
         .stdin(Stdio::null())
         .stdout(Stdio::piped())
         .stderr(Stdio::piped());
      let mut child = system::Running::start(&mut command)?;
      // Drained on its own thread so a chatty ffmpeg never blocks on a full
      // pipe.
      let stderr = child.process.stderr.take().map(|mut stderr| {
         thread::spawn(move || {
            let mut text = Vec::new();
            let _ = stderr.read_to_end(&mut text);
            text
         })
      });
      let followed = child
         .process
         .stdout
         .take()
         .map_or(Ok(0), |stdout| follow(stdout, &at));
      if followed.is_err() {
         child.kill();
      }
      // Waited for in every case, so nothing still writes to the scratch
      // folder once the job ends.
      let status = child.process.wait()?;
      job::cancelled()?;
      let frames = followed?;
      if status.success() {
         return Ok(frames);
      }
      let stderr = stderr
         .and_then(|thread| thread.join().ok())
         .unwrap_or_default();
      Err(Error::Failed(format!(
         "ffmpeg failed: {}",
         first_line(&stderr)
      )))
   }
}

/// The arguments that leave out titles, dates and where it was recorded, which
/// people rarely mean to send.
pub const NO_TAGS: [&str; 4] = ["-map_metadata", "-1", "-map_chapters", "-1"];

/// The arguments that open `input`, and nothing it may point to.
pub fn source(input: &Path) -> Vec<OsString> {
   vec![
      "-protocol_whitelist".into(),
      "file".into(),
      "-format_whitelist".into(),
      FORMATS.into(),
      "-i".into(),
      input.into(),
   ]
}

/// Named after the executable's hash, so a new pin never finds an old build.
fn folder() -> Result<PathBuf> {
   Ok(dirs::data()?.join(format!("{FOLDER}{}", &system::FFMPEG_SHA256[..12])))
}

fn remove_older(current: &Path) {
   let Some(entries) = current.parent().and_then(|dir| fs::read_dir(dir).ok()) else {
      return;
   };
   for entry in entries.flatten() {
      let old = entry.file_name().to_string_lossy().starts_with(FOLDER);
      if old && entry.path() != current {
         let _ = fs::remove_dir_all(entry.path());
      }
   }
}

/// The ffmpegs on `path`, a `PATH` variable.
fn candidates(path: &OsStr) -> impl Iterator<Item = PathBuf> {
   env::split_paths(path)
      // A relative folder would be looked up wherever Discord happens to run.
      .filter(|dir| dir.is_absolute())
      .map(|dir| dir.join(system::FFMPEG))
      .filter(|ffmpeg| {
         // Snap's can't open hidden folders, where the compressed copy goes.
         ffmpeg.is_file()
            && fs::canonicalize(ffmpeg)
               .is_ok_and(|real| real.file_name() != Some(OsStr::new("snap")))
      })
      .collect::<Vec<_>>()
      .into_iter()
}

/// Reads ffmpeg's `-progress` lines until it exits or the job is cancelled,
/// and returns the last frame count.
fn follow(stdout: impl Read, at: impl Fn(f64)) -> Result<u64> {
   let mut frames = 0;
   for line in BufReader::new(stdout).lines() {
      job::cancelled()?;
      let line = line?;
      if let Some(count) = line.strip_prefix("frame=") {
         frames = count.trim().parse().unwrap_or(frames);
      } else if let Some(micros) = line.strip_prefix("out_time_us=")
         && let Ok(micros) = micros.parse::<f64>()
      {
         at(micros / 1.0e6);
      }
   }
   Ok(frames)
}

fn hash(path: &Path) -> io::Result<String> {
   let mut hasher = Sha256::new();
   io::copy(&mut File::open(path)?, &mut hasher)?;
   let digest = hasher.finalize();
   Ok(digest.iter().fold(String::new(), |mut hex, byte| {
      let _ = write!(hex, "{byte:02x}");
      hex
   }))
}

fn verify(path: &Path, sha256: &str) -> Result<()> {
   if hash(path)? == sha256 {
      return Ok(());
   }
   Err(Error::Failed(
      "it doesn't match its pinned SHA-256".to_owned(),
   ))
}

/// The first thing ffmpeg complained about, which names the cause; the
/// last lines only say that it gave up.
fn first_line(text: &[u8]) -> String {
   String::from_utf8_lossy(text)
      .lines()
      .find(|line| !line.trim().is_empty())
      .unwrap_or("no reason given")
      .trim()
      .to_owned()
}

#[cfg(test)]
mod tests {
   use std::{
      env,
      fs,
   };

   use super::{
      candidates,
      remove_older,
      system,
   };

   #[test]
   fn looks_only_in_whole_paths_that_have_one() {
      let dir = env::temp_dir().join(format!("feather-{}-path", std::process::id()));
      let (with, without) = (dir.join("with"), dir.join("without"));
      fs::create_dir_all(&with).expect("a folder");
      fs::create_dir_all(&without).expect("a folder");
      fs::write(with.join(system::FFMPEG), "").expect("a program");
      let path = env::join_paths([&without, &".".into(), &with]).expect("a PATH");
      let found = candidates(&path).collect::<Vec<_>>();
      assert_eq!(found, [with.join(system::FFMPEG)]);
      let _ = fs::remove_dir_all(dir);
   }

   #[test]
   fn a_new_build_takes_the_old_ones_place() {
      let dir = env::temp_dir().join(format!("feather-{}-older", std::process::id()));
      for name in ["ffmpeg-9.1", "ffmpeg-new", "scratch"] {
         fs::create_dir_all(dir.join(name)).expect("a folder");
      }
      remove_older(&dir.join("ffmpeg-new"));
      assert!(!dir.join("ffmpeg-9.1").exists());
      assert!(dir.join("ffmpeg-new").exists() && dir.join("scratch").exists());
      let _ = fs::remove_dir_all(dir);
   }
}
