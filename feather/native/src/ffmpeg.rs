//! ffmpeg and ffprobe from a pinned build for each system, downloaded the first
//! time a job needs them and checked against its SHA-256.

#[cfg_attr(windows, path = "ffmpeg/windows.rs")]
#[cfg_attr(target_os = "linux", path = "ffmpeg/linux.rs")]
mod system;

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
   path::{
      Path,
      PathBuf,
   },
   process::Stdio,
   thread,
};

use serde::Deserialize;
use sha2::{
   Digest,
   Sha256,
};
pub use system::NULL_DEVICE;

use crate::{
   dirs,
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

/// The folder under feather's own.
const FOLDER: &str = "ffmpeg-9.1";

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
   /// Missing on a stream ffmpeg doesn't know.
   #[serde(default)]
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
      let dir = dirs::data()?.join(FOLDER);
      let tools = Self {
         ffmpeg:  dir.join(system::FFMPEG),
         ffprobe: dir.join(system::FFPROBE),
      };
      if tools.ffmpeg.is_file() && tools.ffprobe.is_file() {
         return Ok(tools);
      }
      job::enter(Phase::Preparing);
      fs::create_dir_all(&dir)?;
      let archive = dir.join(system::ARCHIVE);
      let installed = http::download(system::URL, &archive)
         .and_then(|()| verify(&archive))
         .and_then(|()| system::extract(&archive, [&tools.ffmpeg, &tools.ffprobe]));
      // The archive is only a step on the way, kept neither on success nor
      // failure.
      let _ = fs::remove_file(&archive);
      installed?;
      Ok(tools)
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
      let output = system::command(&self.ffprobe)
         .args(["-v", "error"])
         .args(args)
         .arg(input)
         .stdin(Stdio::null())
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
      let mut child = system::command(&self.ffmpeg)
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
   if hex != system::SHA256 {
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

#[cfg(test)]
mod tests {
   use super::ProbeOutput;

   #[test]
   fn a_stream_of_an_unknown_kind_does_not_spoil_the_probe() {
      let probe: ProbeOutput = serde_json::from_str(
         r#"{"streams": [{"disposition": {"attached_pic": 0}}, {"codec_type": "video"}],
             "format": {"duration": "4.5"}}"#,
      )
      .expect("a probe");
      assert_eq!(probe.seconds(), Some(4.5));
   }
}
