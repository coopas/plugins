use std::{
   ffi::OsString,
   fs,
   path::{
      Path,
      PathBuf,
   },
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
   let copy = plain_copy(input, output)?;
   let input = copy.as_deref().unwrap_or(input);
   let animated = tools.frames(input)? > 1;
   let decoded = if animated {
      None
   } else {
      joined(tools, input, output)?
   };
   let input = decoded.as_deref().unwrap_or(input);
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
      // Named, or ffmpeg would take a `%d` in the output for a number.
      args.extend(["-f", "webp"].map(OsString::from));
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

/// A copy of `input` beside `output` when its name has a `%`: ffmpeg takes
/// `%d` in a picture's name for a number, and could open another picture.
fn plain_copy(input: &Path, output: &Path) -> Result<Option<PathBuf>> {
   if !input.as_os_str().as_encoded_bytes().contains(&b'%') {
      return Ok(None);
   }
   let mut copy = output.with_file_name("picked");
   if let Some(extension) = input.extension() {
      copy.set_extension(extension);
   }
   fs::copy(input, &copy)?;
   Ok(Some(copy))
}

/// `input` as a PNG beside `output` when its format may store a picture in
/// tiles, as phones do. ffmpeg joins those on its own, but then takes no
/// filter in the same run.
fn joined(tools: &Tools, input: &Path, output: &Path) -> Result<Option<PathBuf>> {
   let tiled = input.extension().is_some_and(|extension| {
      ["heic", "heif", "avif"]
         .iter()
         .any(|tiled| extension.eq_ignore_ascii_case(tiled))
   });
   if !tiled {
      return Ok(None);
   }
   let png = output.with_file_name("joined.png");
   let args = [
      "-i".into(),
      input.into(),
      "-frames:v".into(),
      "1".into(),
      "-update".into(),
      "1".into(),
      png.clone().into(),
   ];
   tools.run::<_, OsString>(args, |_| {})?;
   Ok(Some(png))
}
