//! What ffmpeg says about files and itself, which spares a second program as
//! large as ffmpeg just to ask.

use crate::media;

/// What a job needs to know about a file.
#[derive(Debug, PartialEq)]
pub struct Probe {
   /// None when the container doesn't say.
   pub seconds:   Option<f64>,
   pub video:     Option<Video>,
   pub has_audio: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Video {
   pub short_side: u32,
   pub fps:        Option<f64>,
}

/// Reads the description of `ffmpeg -i`, None when it couldn't open the file.
pub fn probe(text: &str) -> Option<Probe> {
   let start = text.find("Input #0, ")?;
   let mut probe = Probe {
      seconds:   None,
      video:     None,
      has_audio: false,
   };
   // Raw streams have no length to read, only a guess from their first moments.
   let guessed = text.contains("Estimating duration from bitrate");
   for line in text[start..].lines().map(str::trim_start) {
      if let Some(rest) = line.strip_prefix("Duration: ") {
         probe.seconds = rest
            .split(',')
            .next()
            .and_then(media::clock_seconds)
            .filter(|seconds| *seconds > 0.0 && !guessed);
      } else if line.starts_with("Stream #0:") {
         // Cover art is a picture, not a video.
         if let Some((_, video)) = line.split_once(": Video: ")
            && !line.contains("(attached pic)")
         {
            probe.video = probe.video.or(Some(Video {
               short_side: short_side(video).unwrap_or(0),
               fps:        video
                  .split(", ")
                  .find_map(|part| part.trim().strip_suffix(" fps")?.parse().ok()),
            }));
         }
         probe.has_audio |= line.contains(": Audio: ");
      }
   }
   Some(probe)
}

/// The smaller of a size like `1920x1080`. The codec's tag looks like one too,
/// as `0x31637661`.
fn short_side(video: &str) -> Option<u32> {
   video.split([' ', ',']).find_map(|word| {
      let (width, height) = word.split_once('x')?;
      let side = width.parse::<u32>().ok()?.min(height.parse::<u32>().ok()?);
      (side > 0).then_some(side)
   })
}

/// Why it couldn't open a file, from what it printed.
pub fn reason(text: &str) -> &str {
   let lines = || text.lines().map(str::trim).filter(|line| !line.is_empty());
   lines()
      .find(|line| line.contains("rror") || line.contains("nvalid"))
      .or_else(|| lines().next_back())
      .unwrap_or("no reason given")
}

/// The major version in `ffmpeg -version`. None for a nightly, which counts
/// commits.
pub fn version(text: &str) -> Option<u32> {
   let version = text.strip_prefix("ffmpeg version ")?;
   let version = version.strip_prefix('n').unwrap_or(version);
   version.split(['.', '-', ' ']).next()?.parse().ok()
}

/// Whether `ffmpeg -encoders` lists every one of `names`.
pub fn encodes(text: &str, names: &[&str]) -> bool {
   let listed = text
      .lines()
      .filter_map(|line| line.split_whitespace().nth(1))
      .collect::<Vec<_>>();
   names.iter().all(|name| listed.contains(name))
}

#[cfg(test)]
mod tests {
   use super::{
      Probe,
      Video,
      encodes,
      probe,
      reason,
      version,
   };

   #[test]
   fn reads_a_phone_video() {
      let text = "[mov @ 0x1] a warning\nInput #0, mov,mp4,m4a,3gp,3g2,mj2, from 'a.mov':\n  \
                  Metadata:\n    title           : Duration: 99:00:00.00, Stream #0:9: Audio: x\n  \
                  Duration: 00:01:02.50, start: 0.000000, bitrate: 34178 kb/s\n  Stream \
                  #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt709, \
                  progressive), 1920x1080 [SAR 1:1 DAR 16:9], 34176 kb/s, 59.94 fps, 60 tbr, \
                  15360 tbn (default)\n  Stream #0:1[0x2](und): Audio: aac (LC), 48000 Hz, \
                  stereo\nAt least one output file must be specified\n";
      assert_eq!(
         probe(text),
         Some(Probe {
            seconds:   Some(62.5),
            video:     Some(Video {
               short_side: 1080,
               fps:        Some(59.94),
            }),
            has_audio: true,
         })
      );
   }

   #[test]
   fn cover_art_is_not_a_video() {
      let text = "Input #0, mp3, from 'a.mp3':\n  Duration: N/A, bitrate: 1 kb/s\n  Stream #0:0: \
                  Audio: mp3, 44100 Hz\n  Stream #0:1: Video: mjpeg, yuvj420p, 500x500, 90k tbr \
                  (attached pic)\n";
      assert_eq!(
         probe(text),
         Some(Probe {
            seconds:   None,
            video:     None,
            has_audio: true,
         })
      );
   }

   #[test]
   fn says_why_a_file_does_not_open() {
      let text = "[in#0 @ 0x1] Error opening input: Invalid data found when processing \
                  input\nError opening input file a.mp4.\n";
      assert_eq!(probe(text), None);
      assert!(reason(text).ends_with("Invalid data found when processing input"));
      assert_eq!(reason(""), "no reason given");
   }

   #[test]
   fn reads_versions_as_builders_write_them() {
      assert_eq!(
         version("ffmpeg version 9.1-essentials_build-www.gyan.dev x"),
         Some(9)
      );
      assert_eq!(version("ffmpeg version n8.0.1 Copyright"), Some(8));
      assert_eq!(version("ffmpeg version 7.1.1-1+b1 Copyright"), Some(7));
      assert_eq!(version("ffmpeg version N-12345-gabcdef"), None);
      assert_eq!(version("not ffmpeg"), None);
   }

   #[test]
   fn wants_every_encoder() {
      let text = " V....D libx264              H.264\n A....D aac                  AAC\n";
      assert!(encodes(text, &["libx264", "aac"]));
      assert!(!encodes(text, &["libx264", "libwebp"]));
   }
}
