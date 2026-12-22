//! One way per kind of file to bring it under the target size.

mod archive;
mod audio;
mod image;
mod video;

use std::{
   fs,
   path::{
      Path,
      PathBuf,
   },
};

use crate::{
   error::{
      Error,
      Result,
   },
   ffmpeg::{
      Probe,
      Tools,
   },
   job::{
      self,
      Phase,
   },
   media::Kind,
};

/// Writes `input` in at most `target` bytes to `output`, or to a path beside
/// it with another extension when the content calls for one, and returns
/// where it went.
pub fn compress(kind: Kind, input: &Path, output: &Path, target: u64) -> Result<PathBuf> {
   match kind {
      Kind::Image => image::compress(&tools()?, input, output, target)?,
      Kind::Video => return video::compress(&tools()?, input, output, target),
      Kind::Audio => audio::compress(&tools()?, input, output, target)?,
      Kind::Other => {
         job::enter(Phase::Compressing);
         return archive::compress(input, output, target, &|at| {
            job::cancelled()?;
            job::report(at);
            Ok(())
         });
      },
   }
   Ok(output.to_owned())
}

/// ffmpeg, installed first if needed, with the job moved on to compressing.
fn tools() -> Result<Tools> {
   let tools = Tools::install()?;
   job::enter(Phase::Compressing);
   Ok(tools)
}

/// The length a bitrate is worked out from, which some recordings don't say.
fn seconds(probe: &Probe) -> Result<f64> {
   probe
      .seconds
      .ok_or_else(|| Error::Failed("ffprobe couldn't tell how long the file is".to_owned()))
}

/// Whether the file at `path` came out at most `target` bytes.
fn fits(path: &Path, target: u64) -> Result<bool> {
   Ok(fs::metadata(path)?.len() <= target)
}

fn ensure_fits(path: &Path, target: u64) -> Result<()> {
   if fits(path, target)? {
      Ok(())
   } else {
      Err(Error::TooLarge)
   }
}
