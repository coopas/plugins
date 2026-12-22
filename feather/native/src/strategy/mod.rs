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

#[cfg(test)]
mod tests {
   use std::{
      ffi::OsString,
      fs,
   };

   use super::{
      compress,
      tools,
   };
   use crate::media::Kind;

   /// Every kind ffmpeg handles, from a generated file to one that fits.
   #[test]
   #[ignore = "downloads ffmpeg"]
   fn shrinks_real_media() {
      let dir = std::env::temp_dir().join(format!("feather-{}-media", std::process::id()));
      fs::create_dir_all(&dir).expect("a folder");
      let tools = tools().expect("ffmpeg");
      for (name, source, target) in [
         ("clip.avi", "testsrc2=s=1080x1920:d=4", 400_000),
         (
            "photo.png",
            "nullsrc=s=1500x1501:d=0.04,geq=random(1)*255",
            200_000,
         ),
         ("dance.gif", "testsrc2=s=400x300:d=2:r=10", 60_000),
         ("song.wav", "anoisesrc=d=20", 100_000),
      ] {
         let input = dir.join(name);
         let mut args = ["-f", "lavfi", "-i", source, "-q:v", "1"]
            .map(OsString::from)
            .to_vec();
         args.push(input.clone().into());
         tools.run(args, |_| {}).expect(name);
         assert!(
            fs::metadata(&input).expect(name).len() > target,
            "{name} is too small to test"
         );
         let kind = Kind::of(&input);
         let output = dir.join(format!("out-{}", kind.output_name(name)));
         let output = compress(kind, &input, &output, target).expect(name);
         let size = fs::metadata(&output).expect(name).len();
         assert!(size > 0 && size <= target, "{name} came out at {size}");
         if name == "dance.gif" {
            assert!(tools.frames(&output).expect(name) > 1, "{name} stood still");
         }
      }
      let _ = fs::remove_dir_all(dir);
   }
}
