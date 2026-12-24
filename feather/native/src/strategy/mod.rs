//! One way per kind of file to bring it under the target size.

mod archive;
mod audio;
mod image;
mod split;
mod video;

use std::{
   fs,
   path::{
      Path,
      PathBuf,
   },
};

pub use split::Split;
pub use video::Encoder;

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
   media::Kind,
   mp4,
   priority,
};

/// A compressed copy, and what the user should know before sending it.
pub struct Made {
   pub path:    PathBuf,
   /// The files after `path`, when it took more than one, and how they go
   /// together.
   pub rest:    Option<(Vec<PathBuf>, Split)>,
   /// What a video was encoded with.
   pub encoder: Option<Encoder>,
   /// The shorter side of a video, before and after.
   pub sides:   Option<(u32, u32)>,
   /// Whether it lost enough quality to notice.
   pub rough:   bool,
}

/// Writes `input` in at most `target` bytes to `output`, or to a path beside
/// it with another extension when the content calls for one. Everything but an
/// archive needs `tools`. A video is encoded with `encoder` where that works.
pub fn compress(
   tools: Option<&Tools>,
   kind: Kind,
   input: &Path,
   output: &Path,
   target: u64,
   encoder: Encoder,
) -> Result<Made> {
   let tools = || tools.ok_or_else(|| Error::Failed("ffmpeg is missing".to_owned()));
   match kind {
      Kind::Image => image::compress(tools()?, input, output, target),
      Kind::Video => video::compress(tools()?, input, output, target, encoder),
      Kind::Audio => audio::compress(tools()?, input, output, target),
      Kind::Other => {
         priority::step_back();
         let (mut paths, split) = archive::compress(input, output, target, &|at| {
            job::cancelled()?;
            job::report(at);
            Ok(())
         })?;
         Ok(Made {
            path:    paths.remove(0),
            rest:    split.map(|split| (paths, split)),
            encoder: None,
            sides:   None,
            rough:   false,
         })
      },
   }
}

/// Refuses a video or recording that can't fit however it is encoded, when its
/// header says so, before anything is downloaded for it.
pub fn check_length(kind: Kind, input: &Path, target: u64) -> Result<()> {
   let Some(movie) = mp4::read(input) else {
      return Ok(());
   };
   // A picture track in a recording holds its chapters' covers.
   let has_video = movie.has_video && kind == Kind::Video;
   let longest = budget::longest(target, has_video, movie.has_audio);
   if movie.seconds >= f64::from(longest) + 1.0 {
      return Err(Error::TooLong(longest));
   }
   Ok(())
}

/// The length a bitrate is worked out from, which some recordings don't say.
fn seconds(probe: &Probe) -> Result<f64> {
   probe
      .seconds
      .ok_or_else(|| Error::Failed("ffmpeg couldn't tell how long the file is".to_owned()))
}

/// Whether the file at `path` came out at most `target` bytes.
fn fits(path: &Path, target: u64) -> Result<bool> {
   Ok(fs::metadata(path)?.len() <= target)
}

#[cfg(test)]
mod tests {
   use std::{
      ffi::OsString,
      fs,
      path::Path,
      sync::LazyLock,
   };

   use super::{
      Encoder,
      check_length,
   };
   use crate::{
      budget::{
         self,
         Codec,
      },
      error::{
         Error,
         Result,
      },
      ffmpeg::Tools,
      media::Kind,
   };

   fn compress(
      tools: Option<&Tools>,
      kind: Kind,
      input: &Path,
      output: &Path,
      target: u64,
   ) -> Result<super::Made> {
      super::compress(tools, kind, input, output, target, Encoder::DEFAULT)
   }

   /// ffmpeg, installed by one test while the others wait.
   fn tools() -> &'static Tools {
      static TOOLS: LazyLock<Tools> =
         LazyLock::new(|| Tools::find().unwrap_or_else(|| Tools::install().expect("ffmpeg")));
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
         let output = compress(Some(tools), kind, &input, &wanted, target)
            .expect(name)
            .path;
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
      let tools = tools();
      let input = dir.join("photo.heic");
      crate::http::download(
         "https://raw.githubusercontent.com/nokiatech/heif_conformance/master/conformance_files/\
          C007.heic",
         &input,
      )
      .expect("a photo");
      let output = compress(
         Some(tools),
         Kind::Image,
         &input,
         &dir.join("photo.webp"),
         100_000,
      )
      .expect("fits")
      .path;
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
         let output = compress(Some(tools), kind, &input, &output, target)
            .expect(name)
            .path;
         let size = fs::metadata(&output).expect(name).len();
         assert!(size > 0 && size <= target, "{name} came out at {size}");
         if name == "dance.gif" {
            assert!(
               super::image::is_animated_webp(&output).expect(name),
               "{name} stood still"
            );
            // A phone's ffmpeg can't read one, and says so itself.
            let again = compress(Some(tools), kind, &output, &dir.join("again.webp"), 30_000);
            if cfg!(target_os = "android") {
               assert!(again.is_err_and(|err| err.to_string().contains("on a phone")));
            } else {
               again.expect("a smaller one");
            }
         }
      }
      let _ = fs::remove_dir_all(dir);
   }

   /// Phones write where a video was taken into it.
   #[test]
   #[ignore = "downloads ffmpeg"]
   fn leaves_out_where_it_was_taken() {
      let dir = std::env::temp_dir().join(format!("feather-{}-tags", std::process::id()));
      fs::create_dir_all(&dir).expect("a folder");
      let tools = tools();
      for (name, source, target) in [
         ("clip.mkv", "testsrc2=s=1280x720:d=2:r=60", 100_000),
         ("memo.mka", "anoisesrc=d=20", 100_000),
      ] {
         let input = dir.join(name);
         let mut args = ["-f", "lavfi", "-i", source, "-q:v", "1"]
            .map(OsString::from)
            .to_vec();
         args.extend(
            [
               "-metadata",
               "location=+12.3456-065.4321/",
               "-metadata:s:0",
               "title=+12.3456-065.4321/",
            ]
            .map(OsString::from),
         );
         args.push(input.clone().into());
         tools.run(args, |_| {}).expect(name);
         let holds_place = |path: &Path| {
            fs::read(path)
               .expect(name)
               .windows(8)
               .any(|bytes| bytes == b"+12.3456")
         };
         assert!(holds_place(&input), "{name} never had a place");
         let kind = if name == "clip.mkv" {
            Kind::Video
         } else {
            Kind::Audio
         };
         let output = dir.join(kind.output_name(name));
         let made = compress(Some(tools), kind, &input, &output, target).expect(name);
         assert!(!holds_place(&made.path), "{name} still says where");
      }
      let _ = fs::remove_dir_all(dir);
   }

   /// Cameras write the same into a photo's EXIF.
   #[test]
   #[ignore = "downloads ffmpeg"]
   fn leaves_out_what_a_photo_says() {
      let dir = std::env::temp_dir().join(format!("feather-{}-exif", std::process::id()));
      fs::create_dir_all(&dir).expect("a folder");
      let tools = tools();
      let input = dir.join("photo.jpg");
      let source = "nullsrc=s=800x600:d=0.04,geq=random(1)*255";
      let args = ["-f", "lavfi", "-i", source, "-frames:v", "1", "-q:v", "1"];
      let mut args = args.map(OsString::from).to_vec();
      args.push(input.clone().into());
      tools.run(args, |_| {}).expect("a photo");
      // One text field, `ImageDescription`, its text right after the list.
      let place = b"+12.3456-065.4321\0";
      let mut exif =
         b"Exif\0\0II*\0\x08\0\0\0\x01\0\x0e\x01\x02\0\x12\0\0\0\x1a\0\0\0\0\0\0\0".to_vec();
      exif.extend(place);
      let size = u16::try_from(exif.len() + 2).expect("a small block");
      let mut photo = fs::read(&input).expect("a photo");
      let block = [&[0xFF, 0xE1][..], &size.to_be_bytes(), &exif].concat();
      photo.splice(2..2, block);
      fs::write(&input, photo).expect("a photo");
      let made = compress(
         Some(tools),
         Kind::Image,
         &input,
         &dir.join("photo.webp"),
         100_000,
      )
      .expect("fits");
      let output = fs::read(made.path).expect("a picture");
      assert!(!output.windows(8).any(|bytes| bytes == b"+12.3456"));
      let _ = fs::remove_dir_all(dir);
   }

   #[test]
   #[ignore = "downloads ffmpeg"]
   fn a_starved_video_keeps_every_other_frame() {
      let dir = std::env::temp_dir().join(format!("feather-{}-fps", std::process::id()));
      fs::create_dir_all(&dir).expect("a folder");
      let tools = tools();
      let input = dir.join("clip.mkv");
      let args = [
         "-f",
         "lavfi",
         "-i",
         "testsrc2=s=1280x720:d=4:r=50",
         "-q:v",
         "1",
      ];
      let mut args = args.map(OsString::from).to_vec();
      args.push(input.clone().into());
      tools.run(args, |_| {}).expect("a clip");
      let output = dir.join("clip.mp4");
      let refused = compress(Some(tools), Kind::Video, &input, &output, 10_000);
      assert!(matches!(refused, Err(Error::TooLong(0))));
      let made = compress(Some(tools), Kind::Video, &input, &output, 200_000).expect("fits");
      let video = tools.probe(&made.path).expect("a probe").video;
      assert_eq!(video.and_then(|video| video.fps), Some(25.0));
      assert_eq!(made.sides, Some((720, 480)));
      // An MP4 says how long it is up front.
      assert!(matches!(
         check_length(Kind::Video, &made.path, 10_000),
         Err(Error::TooLong(0))
      ));
      assert!(check_length(Kind::Video, &made.path, 200_000).is_ok());
      assert!(check_length(Kind::Video, &input, 10_000).is_ok());
      let _ = fs::remove_dir_all(dir);
   }

   /// The longest media said to fit does, though noise is the hardest there is.
   #[test]
   #[ignore = "downloads ffmpeg"]
   fn the_longest_that_fits_does() {
      let dir = std::env::temp_dir().join(format!("feather-{}-longest", std::process::id()));
      fs::create_dir_all(&dir).expect("a folder");
      let tools = tools();
      let target = 400_000;
      let audio = budget::longest(target, false, true);
      let video = budget::longest(target, true, true);
      let stereo = |seconds| {
         format!(
            "anoisesrc=c=pink:r=48000:s=1:d={seconds}[l];anoisesrc=c=pink:r=48000:s=2:\
             d={seconds}[r];[l][r]join=inputs=2:channel_layout=stereo"
         )
      };
      let picture = format!("testsrc2=s=854x480:r=30:d={video},noise=alls=40:allf=t");
      for (name, sources) in [
         ("long.flac", vec![stereo(audio)]),
         ("long.mkv", vec![picture, stereo(video)]),
      ] {
         let input = dir.join(name);
         let mut args = Vec::new();
         for source in &sources {
            args.extend(["-f", "lavfi", "-i", source].map(OsString::from));
         }
         args.extend(["-q:v", "5"].map(OsString::from));
         args.push(input.clone().into());
         tools.run(args, |_| {}).expect(name);
         let kind = Kind::of(&input);
         let output = dir.join(kind.output_name(name));
         let made = compress(Some(tools), kind, &input, &output, target);
         assert!(made.is_ok(), "{name}: {:?}", made.err());
      }
      let _ = fs::remove_dir_all(dir);
   }

   /// Raw AAC says nothing about its length, and ffmpeg guesses it from the
   /// first moments.
   #[test]
   #[ignore = "downloads ffmpeg"]
   fn measures_what_ffmpeg_only_guesses() {
      let dir = std::env::temp_dir().join(format!("feather-{}-guess", std::process::id()));
      fs::create_dir_all(&dir).expect("a folder");
      let tools = tools();
      let input = dir.join("quiet-start.aac");
      let source = "aevalsrc='if(lt(t,20),0,random(0))':d=60";
      let mut args = ["-f", "lavfi", "-i", source].map(OsString::from).to_vec();
      args.push(input.clone().into());
      tools.run(args, |_| {}).expect("a sound");
      let seconds = tools.probe(&input).expect("a probe").seconds;
      assert!(
         seconds.is_some_and(|seconds| (seconds - 60.0).abs() < 1.0),
         "{seconds:?}"
      );
      let _ = fs::remove_dir_all(dir);
   }

   /// Audiobooks carry their chapters' pictures as a video track.
   #[test]
   #[ignore = "downloads ffmpeg"]
   fn an_audiobook_is_as_long_as_audio_may_be() {
      let dir = std::env::temp_dir().join(format!("feather-{}-book", std::process::id()));
      fs::create_dir_all(&dir).expect("a folder");
      let input = dir.join("book.m4a");
      let args = [
         "-f",
         "lavfi",
         "-i",
         "testsrc2=s=64x64:r=1:d=60",
         "-f",
         "lavfi",
         "-i",
         "anoisesrc=d=60",
         "-f",
         "mp4",
      ];
      let mut args = args.map(OsString::from).to_vec();
      args.push(input.clone().into());
      tools().run(args, |_| {}).expect("a book");
      assert!(check_length(Kind::Audio, &input, 500_000).is_ok());
      assert!(check_length(Kind::Video, &input, 500_000).is_err());
      let _ = fs::remove_dir_all(dir);
   }

   /// Every choice makes a video that fits, in its own codec or, where this
   /// computer lacks it, a stand-in it says so about.
   #[test]
   #[ignore = "downloads ffmpeg"]
   fn encodes_with_what_was_chosen() {
      let dir = std::env::temp_dir().join(format!("feather-{}-codecs", std::process::id()));
      fs::create_dir_all(&dir).expect("a folder");
      let tools = tools();
      let input = dir.join("clip.mkv");
      let picture = "testsrc2=s=1920x1080:d=4:r=30,noise=alls=30:allf=t";
      let mut args = ["-f", "lavfi", "-i", picture, "-f", "lavfi", "-i"].to_vec();
      args.extend([
         "anoisesrc=d=4",
         "-c:v",
         "libx264",
         "-preset",
         "ultrafast",
         "-qp",
         "18",
      ]);
      let mut args = args.into_iter().map(OsString::from).collect::<Vec<_>>();
      args.push(input.clone().into());
      tools.run(args, |_| {}).expect("a clip");
      for (codec, called) in [
         (Codec::H264, "h264"),
         (Codec::H265, "hevc"),
         (Codec::Av1, "av1"),
      ] {
         for gpu in [false, true] {
            let wanted = Encoder { codec, gpu };
            let output = dir.join(format!("{called}-{gpu}.mp4"));
            let target = 1_000_000;
            let start = std::time::Instant::now();
            let made = super::compress(Some(tools), Kind::Video, &input, &output, target, wanted)
               .expect(called);
            let size = fs::metadata(&made.path).expect("a size").len();
            let used = made.encoder.expect("an encoder");
            println!(
               "{wanted:?} used {used:?}: {size} bytes, {:?}, {:?}",
               made.sides,
               start.elapsed()
            );
            assert!(size > 0 && size <= target, "{called} came out at {size}");
            assert!(gpu || used == wanted, "{wanted:?} became {used:?}");
            let video = tools.probe(&made.path).expect("a probe").video;
            assert!(video.is_some_and(|video| video.short_side > 0));
         }
      }
      let _ = fs::remove_dir_all(dir);
   }
}
