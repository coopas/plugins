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
      sync::LazyLock,
   };

   use super::compress;
   use crate::{
      ffmpeg::Tools,
      media::Kind,
   };

   /// ffmpeg, installed by one test while the others wait.
   fn tools() -> &'static Tools {
      static TOOLS: LazyLock<Tools> = LazyLock::new(|| super::tools().expect("ffmpeg"));
      &TOOLS
   }

   /// Names ffmpeg or the system would otherwise trip over: `%d` stands for a
   /// number in ffmpeg's picture names, and Windows stops many programs at 260
   /// characters.
   #[test]
   #[ignore = "downloads ffmpeg"]
   fn shrinks_media_with_awkward_names() {
      let dir = std::env::temp_dir().join(format!("feather-{}-names", std::process::id()));
      let out = dir.join("out");
      fs::create_dir_all(&out).expect("a folder");
      let tools = tools();
      let long = format!("{}.avi", "a".repeat(200));
      for (name, source, target) in [
         ("50%desconto.png", "testsrc2=s=400x300:d=0.04", 20_000),
         (long.as_str(), "testsrc2=s=320x240:d=2", 60_000),
      ] {
         let input = dir.join(name);
         let made = dir.join(format!("made.{}", &name[name.len() - 3..]));
         let mut args = ["-f", "lavfi", "-i", source, "-q:v", "1"]
            .map(OsString::from)
            .to_vec();
         args.push(made.clone().into());
         tools.run(args, |_| {}).expect(name);
         fs::rename(made, &input).expect(name);
         // What ffmpeg would take `%d` for, and send in the picked one's place.
         fs::write(dir.join("501esconto.png"), "another picture").expect("a neighbor");
         let kind = Kind::of(&input);
         let wanted = out.join(kind.output_name(name));
         let output = compress(kind, &input, &wanted, target).expect(name);
         assert_eq!(output, wanted);
         let size = fs::metadata(&output).expect(name).len();
         assert!(size > 0 && size <= target, "{name} came out at {size}");
      }
      let _ = fs::remove_dir_all(dir);
   }

   /// A picture stored in tiles, like every photo from an iPhone.
   #[test]
   #[ignore = "downloads ffmpeg and a photo"]
   fn shrinks_a_tiled_photo() {
      let dir = std::env::temp_dir().join(format!("feather-{}-tiles", std::process::id()));
      fs::create_dir_all(&dir).expect("a folder");
      tools();
      let input = dir.join("photo.heic");
      crate::http::download(
         "https://raw.githubusercontent.com/nokiatech/heif_conformance/master/conformance_files/\
          C007.heic",
         &input,
      )
      .expect("a photo");
      let output = compress(Kind::Image, &input, &dir.join("photo.webp"), 100_000).expect("fits");
      assert!(fs::metadata(output).expect("a size").len() <= 100_000);
      let _ = fs::remove_dir_all(dir);
   }

   /// Every kind ffmpeg handles, from a generated file to one that fits.
   #[test]
   #[ignore = "downloads ffmpeg"]
   fn shrinks_real_media() {
      let dir = std::env::temp_dir().join(format!("feather-{}-media", std::process::id()));
      fs::create_dir_all(&dir).expect("a folder");
      let tools = tools();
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
