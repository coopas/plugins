use std::{
   ffi::OsString,
   path::Path,
};

use super::ensure_fits;
use crate::{
   budget,
   error::{
      Error,
      Result,
   },
   ffmpeg::{
      Probe,
      Tools,
   },
   job,
};

pub fn compress(tools: &Tools, input: &Path, output: &Path, target: u64) -> Result<()> {
   encode(tools, &tools.probe(input)?, input, output, target)
}

/// Opus at the bitrate that fills `target`, capped where more stops helping.
pub fn encode(
   tools: &Tools,
   probe: &Probe,
   input: &Path,
   output: &Path,
   target: u64,
) -> Result<()> {
   let seconds = super::seconds(probe)?;
   let kbps = budget::audio_kbps(target, seconds).ok_or(Error::TooLarge)?;
   let mut args = vec![OsString::from("-i"), input.into()];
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
      .map(OsString::from),
   );
   args.push(output.into());
   tools.run(args, |at| job::report(at / seconds))?;
   ensure_fits(output, target)
}
