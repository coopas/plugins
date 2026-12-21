use std::{
   ffi::OsString,
   fs,
   path::Path,
};

use crate::{
   budget::ImageAttempt,
   error::{
      Error,
      Result,
   },
   ffmpeg::Tools,
   job,
};

/// WebP's largest side, which libwebp refuses to go past.
const MAX_SIDE: u32 = 16_383;
/// Each guided by the last, so a few are enough.
const ATTEMPTS: u32 = 6;

/// WebP at lower quality, or smaller by about what it takes, until it fits.
/// An animated picture stays animated.
pub fn compress(tools: &Tools, input: &Path, output: &Path, target: u64) -> Result<()> {
   let animated = tools.frames(input)? > 1;
   // An animation encodes every frame per attempt, and the fastest effort
   // halves that time for about the same size.
   let (encoder, options) = if animated {
      ("libwebp_anim", ["-loop", "0", "-compression_level", "1"])
   } else {
      ("libwebp", ["-frames:v", "1", "-compression_level", "4"])
   };
   let mut attempt = ImageAttempt::FIRST;
   for done in 0..ATTEMPTS {
      job::report(f64::from(done) / f64::from(ATTEMPTS));
      let scale = attempt.scale;
      // Scaled, then fitted inside WebP's largest size with its shape kept.
      let filter = format!(
         "scale='max(1,min(iw*{scale:.4},{MAX_SIDE}))':'max(1,min(ih*{scale:.4},{MAX_SIDE}))':\
          force_original_aspect_ratio=decrease"
      );
      let mut args = vec![OsString::from("-i"), input.into()];
      args.extend(
         [
            "-vf",
            &filter,
            "-c:v",
            encoder,
            "-quality",
            &attempt.quality.to_string(),
         ]
         .into_iter()
         .chain(options)
         .map(OsString::from),
      );
      args.push(output.into());
      tools.run(args, |_| {})?;
      let size = fs::metadata(output)?.len();
      if size <= target {
         return Ok(());
      }
      attempt = attempt.next(size, target).ok_or(Error::TooLarge)?;
   }
   Err(Error::TooLarge)
}
