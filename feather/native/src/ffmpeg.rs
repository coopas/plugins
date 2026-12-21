//! ffmpeg and ffprobe from a pinned Windows build, downloaded the first time a
//! job needs them and checked against its SHA-256.

use std::{
   cell::Cell,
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
   os::windows::process::CommandExt,
   path::{
      Path,
      PathBuf,
   },
   process::{
      Command,
      Stdio,
   },
   thread,
};

use serde::Deserialize;
use sha2::{
   Digest,
   Sha256,
};

use crate::{
   error::{
      Error,
      Result,
   },
   http,
   job::{
      self,
      Phase,
   },
   media,
};

/// Gyan Doshi's essentials build, which has libx264, libwebp and libopus.
const URL: &str =
   "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip";
const SHA256: &str = "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd";
/// Where the executables sit inside the archive.
const BIN: &str = "ffmpeg-9.1-essentials_build/bin";
/// The folder under Sunbird's own, so uninstalling Sunbird removes it.
const FOLDER: &str = "Sunbird/feather/ffmpeg-9.1";
/// `CREATE_NO_WINDOW`, so no console flashes over Discord.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct Tools {
   ffmpeg:  PathBuf,
   ffprobe: PathBuf,
}

/// What a job needs to know about a video or audio file.
pub struct Probe {
   /// None when neither the container nor its streams say.
   pub seconds:   Option<f64>,
   pub has_video: bool,
   pub has_audio: bool,
}

#[derive(Deserialize)]
struct ProbeOutput {
   #[serde(default)]
   streams: Vec<Stream>,
   format:  Format,
}

#[derive(Deserialize)]
struct Stream {
   codec_type:  String,
   duration:    Option<String>,
   #[serde(default)]
   tags:        Tags,
   #[serde(default)]
   disposition: Disposition,
}

#[derive(Default, Deserialize)]
struct Tags {
   #[serde(rename = "DURATION")]
   duration: Option<String>,
}

#[derive(Default, Deserialize)]
struct Disposition {
   /// Set on cover art, which is a picture and not a video.
   #[serde(default)]
   attached_pic: u8,
}

#[derive(Deserialize)]
struct Format {
   duration: Option<String>,
}

impl ProbeOutput {
   fn seconds(&self) -> Option<f64> {
      let positive = |seconds: &f64| seconds.is_finite() && *seconds > 0.0;
      let parse = |text: &Option<String>| text.as_deref().and_then(|text| text.parse().ok());
      parse(&self.format.duration).filter(positive).or_else(|| {
         self
            .streams
            .iter()
            .filter_map(|stream| {
               parse(&stream.duration).or_else(|| {
                  stream
                     .tags
                     .duration
                     .as_deref()
                     .and_then(media::clock_seconds)
               })
            })
            .filter(positive)
            .reduce(f64::max)
      })
   }
}

impl Tools {
   /// The tools, downloading them first when they are missing.
   pub fn install() -> Result<Self> {
      let local = std::env::var_os("LOCALAPPDATA")
         .filter(|local| !local.is_empty())
         .ok_or_else(|| Error::Failed("LOCALAPPDATA is not set".to_owned()))?;
      let dir = Path::new(&local).join(FOLDER);
      let tools = Self {
         ffmpeg:  dir.join("ffmpeg.exe"),
         ffprobe: dir.join("ffprobe.exe"),
      };
      if tools.ffmpeg.is_file() && tools.ffprobe.is_file() {
         return Ok(tools);
      }
      job::enter(Phase::Preparing);
      fs::create_dir_all(&dir)?;
      let archive = dir.join("download.zip");
      let installed = http::download(URL, &archive)
         .and_then(|()| verify(&archive))
         .and_then(|()| tools.extract(&archive));
      // The archive is only a step on the way, kept neither on success nor
      // failure.
      let _ = fs::remove_file(&archive);
      installed?;
      Ok(tools)
   }

   fn extract(&self, archive: &Path) -> Result<()> {
      let mut zip = zip::ZipArchive::new(File::open(archive)?)
         .map_err(|err| Error::Failed(format!("the ffmpeg download is damaged: {err}")))?;
      for target in [&self.ffmpeg, &self.ffprobe] {
         let name = target
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or_default();
         let mut entry = zip
            .by_name(&format!("{BIN}/{name}"))
            .map_err(|err| Error::Failed(format!("the ffmpeg download has no {name}: {err}")))?;
         // Written aside and renamed, so a half-written executable never looks
         // installed.
         let partial = target.with_extension("partial");
         io::copy(&mut entry, &mut File::create(&partial)?)?;
         fs::rename(&partial, target)?;
      }
      Ok(())
   }

   pub fn probe(&self, input: &Path) -> Result<Probe> {
      let output = self.ffprobe(
         &[
            "-show_entries",
            "format=duration:stream=codec_type,duration:stream_tags=DURATION:\
             stream_disposition=attached_pic",
            "-of",
            "json",
         ],
         input,
      )?;
      let parsed: ProbeOutput = serde_json::from_slice(&output)
         .map_err(|err| Error::Failed(format!("ffprobe answered oddly: {err}")))?;
      let has = |kind: &str| {
         parsed
            .streams
            .iter()
            .any(|stream| stream.codec_type == kind && stream.disposition.attached_pic == 0)
      };
      Ok(Probe {
         seconds:   match parsed.seconds() {
            Some(seconds) => Some(seconds),
            None => self.measure(input)?,
         },
         has_video: has("video"),
         has_audio: has("audio"),
      })
   }

   /// How long `input` plays, read off a pass that copies its streams to
   /// nowhere, for recordings whose container never says (from a browser or a
   /// live stream). Quick, since nothing is decoded.
   fn measure(&self, input: &Path) -> Result<Option<f64>> {
      let end = Cell::new(0.0_f64);
      let mut args = vec![OsString::from("-i"), input.into()];
      args.extend(
         [
            "-map", "0:v:0?", "-map", "0:a:0?", "-c", "copy", "-f", "null", "NUL",
         ]
         .map(OsString::from),
      );
      self.run(args, |at| end.set(end.get().max(at)))?;
      Ok(Some(end.get()).filter(|seconds| *seconds > 0.0))
   }

   /// How many frames a picture has, more than one when it is animated.
   pub fn frames(&self, input: &Path) -> Result<u64> {
      let output = self.ffprobe(
         &[
            "-select_streams",
            "v:0",
            "-count_packets",
            "-show_entries",
            "stream=nb_read_packets",
            "-of",
            "csv=p=0",
         ],
         input,
      )?;
      Ok(String::from_utf8_lossy(&output).trim().parse().unwrap_or(1))
   }

   fn ffprobe(&self, args: &[&str], input: &Path) -> Result<Vec<u8>> {
      let output = Command::new(&self.ffprobe)
         .args(["-v", "error"])
         .args(args)
         .arg(input)
         .stdin(Stdio::null())
         .creation_flags(CREATE_NO_WINDOW)
         .output()?;
      if !output.status.success() {
         return Err(Error::Failed(format!(
            "ffprobe couldn't read the file: {}",
            first_line(&output.stderr)
         )));
      }
      Ok(output.stdout)
   }

   /// Runs ffmpeg with `args`, passing `at` how many seconds of media it has
   /// written so far, and stopping it when the job is cancelled.
   pub fn run<I, S>(&self, args: I, at: impl Fn(f64)) -> Result<()>
   where
      I: IntoIterator<Item = S>,
      S: AsRef<OsStr>,
   {
      let mut child = Command::new(&self.ffmpeg)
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
         .stderr(Stdio::piped())
         .creation_flags(CREATE_NO_WINDOW)
         .spawn()?;
      // Drained on its own thread so a chatty ffmpeg never blocks on a full
      // pipe.
      let stderr = child.stderr.take().map(|mut stderr| {
         thread::spawn(move || {
            let mut text = Vec::new();
            let _ = stderr.read_to_end(&mut text);
            text
         })
      });
      let followed = child
         .stdout
         .take()
         .map_or(Ok(()), |stdout| follow(stdout, &at));
      if followed.is_err() {
         // It may have just exited on its own, which is just as good.
         let _ = child.kill();
      }
      // Waited for in every case, so nothing still writes to the scratch
      // folder once the job ends.
      let status = child.wait()?;
      job::cancelled()?;
      followed?;
      if status.success() {
         return Ok(());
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

/// Reads ffmpeg's `-progress` lines until it exits or the job is cancelled.
fn follow(stdout: impl Read, at: impl Fn(f64)) -> Result<()> {
   for line in BufReader::new(stdout).lines() {
      job::cancelled()?;
      if let Some(micros) = line?.strip_prefix("out_time_us=")
         && let Ok(micros) = micros.parse::<f64>()
      {
         at(micros / 1.0e6);
      }
   }
   Ok(())
}

fn verify(archive: &Path) -> Result<()> {
   let mut hasher = Sha256::new();
   io::copy(&mut File::open(archive)?, &mut hasher)?;
   let digest = hasher.finalize();
   let hex = digest.iter().fold(String::new(), |mut hex, byte| {
      let _ = write!(hex, "{byte:02x}");
      hex
   });
   if hex != SHA256 {
      return Err(Error::Failed(
         "the ffmpeg download doesn't match its pinned SHA-256".to_owned(),
      ));
   }
   Ok(())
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
