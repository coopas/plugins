use std::{
   ffi::OsString,
   fs,
   path::Path,
};

use super::Made;
use crate::{
   budget,
   error::{
      Error,
      Result,
   },
   ffmpeg::{
      NO_TAGS,
      Probe,
      Tools,
      source,
   },
   job,
};

/// Encodes that came out too large get this many tries in all.
const ATTEMPTS: usize = 3;
/// Below this, music audibly suffers.
const ROUGH_KBPS: u32 = 48;

pub fn compress(tools: &Tools, input: &Path, output: &Path, target: u64) -> Result<Made> {
   encode(tools, &tools.probe(input)?, input, output, target)
}

/// Opus at the bitrate that fills `target`, capped where more stops helping.
pub fn encode(
   tools: &Tools,
   probe: &Probe,
   input: &Path,
   output: &Path,
   target: u64,
) -> Result<Made> {
   let seconds = super::seconds(probe)?;
   let mut kbps = budget::audio_kbps(target, seconds)
      .ok_or_else(|| Error::TooLong(budget::longest(target, false, true)))?;
   for done in 0..ATTEMPTS {
      if done > 0 {
         job::next_try();
      }
      tools.run(arguments(kbps, input, output), |at| {
         job::report(at / seconds)
      })?;
      let size = fs::metadata(output)?.len();
      if size <= target {
         return Ok(Made {
            path:    output.to_owned(),
            rest:    None,
            encoder: None,
            sides:   None,
            rough:   kbps < ROUGH_KBPS,
         });
      }
      kbps = budget::less_audio(kbps, size, target).ok_or(Error::TooLarge)?;
   }
   Err(Error::TooLarge)
}

fn arguments(kbps: u32, input: &Path, output: &Path) -> Vec<OsString> {
   let mut args = source(input);
   args.extend(
      [
         "-map",
         "0:a:0",
         // Stereo, since libopus refuses some surround layouts and the
         // bitrates here can't carry more channels well anyway.
         "-ac",
         "2",
         "-c:a",
         "libopus",
         "-b:a",
         &format!("{kbps}k"),
         // Keeps the average where it was asked, so the size is predictable.
         "-vbr",
         "constrained",
      ]
      .into_iter()
      .chain(NO_TAGS)
      .map(OsString::from),
   );
   args.push(output.into());
   args
}
