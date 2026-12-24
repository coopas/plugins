use std::{
   ffi::OsString,
   fs,
   path::Path,
};

use super::{
   Made,
   audio,
};
use crate::{
   budget::{
      self,
      Codec,
      VideoPlan,
   },
   error::{
      Error,
      Result,
   },
   ffmpeg::{
      NO_TAGS,
      NULL_DEVICE,
      Tools,
      Video,
      source,
   },
   job::{
      self,
      Phase,
   },
};

/// Encodes that came out too large get this many tries in all.
const ATTEMPTS: usize = 3;
/// A phone's video chip is quick, and may need two for the size of the picture
/// alone.
const CHIP_ATTEMPTS: usize = 5;
/// How much of the work pass 1 is, since it skips the slow decisions.
const FIRST_PASS: f64 = 0.4;
/// Below this, the loss shows at any size.
const ROUGH_KBPS: u32 = 300;
const X264: &str = "libx264";
const PHONE: bool = cfg!(target_os = "android");

/// What a video is encoded with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Encoder {
   pub codec: Codec,
   /// Whether the graphics card does it: faster, at some loss of quality.
   pub gpu:   bool,
}

impl Encoder {
   /// Plays everywhere, and is part of every ffmpeg feather takes.
   pub const DEFAULT: Self = Self {
      codec: Codec::H264,
      gpu:   false,
   };

   /// ffmpeg's names for it, for NVIDIA, AMD and Intel in turn on a graphics
   /// card. A phone's chip has the same one whoever made it.
   const fn names(self) -> &'static [&'static str] {
      match (self.codec, self.gpu) {
         (Codec::H264, true) if PHONE => &["h264_mediacodec"],
         (Codec::H265, true) if PHONE => &["hevc_mediacodec"],
         (Codec::Av1, true) if PHONE => &["av1_mediacodec"],
         (Codec::H264, false) => &[X264],
         (Codec::H265, false) => &["libx265"],
         (Codec::Av1, false) => &["libsvtav1", "libaom-av1"],
         (Codec::H264, true) => &["h264_nvenc", "h264_amf", "h264_qsv"],
         (Codec::H265, true) => &["hevc_nvenc", "hevc_amf", "hevc_qsv"],
         (Codec::Av1, true) => &["av1_nvenc", "av1_amf", "av1_qsv"],
      }
   }

   /// This one, then what stands in where it doesn't work: the same codec on
   /// the processor, and the default at last.
   fn with_stand_ins(self) -> Vec<Self> {
      let mut encoders = vec![self];
      for other in [Self { gpu: false, ..self }, Self::DEFAULT] {
         if !encoders.contains(&other) {
            encoders.push(other);
         }
      }
      encoders
   }
}

/// `input` as an MP4 at the bitrate that fills `target`, so the result lands
/// just under it at the best quality that fits. Encoded with `wanted`, or
/// whatever stands in for it when this computer can't. Returns where it went: a
/// file with no picture, like an audio-only `.mp4`, becomes Opus instead.
pub fn compress(
   tools: &Tools,
   input: &Path,
   output: &Path,
   target: u64,
   wanted: Encoder,
) -> Result<Made> {
   let probe = tools.probe(input)?;
   let Some(video) = probe.video else {
      let audio = output.with_extension("ogg");
      return audio::encode(tools, &probe, input, &audio, target);
   };
   let clip = Clip {
      input,
      output,
      target,
      video,
      seconds: super::seconds(&probe)?,
      has_audio: probe.has_audio,
   };
   let mut failed = Error::TooLarge;
   for encoder in wanted.with_stand_ins() {
      for name in encoder.names() {
         match clip.encode(tools, encoder, name) {
            // Which encoders a computer has shows only by trying: ffmpeg lists
            // the ones for every graphics card.
            Err(err @ (Error::Failed(_) | Error::TooLarge)) => failed = err,
            done => return done,
         }
         job::enter(Phase::Compressing);
      }
   }
   Err(failed)
}

/// A video to encode, and where to.
struct Clip<'a> {
   input:     &'a Path,
   output:    &'a Path,
   target:    u64,
   video:     Video,
   seconds:   f64,
   has_audio: bool,
}

impl Clip<'_> {
   /// Encodes it with ffmpeg's encoder `name`, at a lower bitrate each time it
   /// comes out too large.
   fn encode(&self, tools: &Tools, encoder: Encoder, name: &str) -> Result<Made> {
      let mut plan = VideoPlan::new(encoder.codec, self.target, self.seconds, self.has_audio)
         .ok_or_else(|| Error::TooLong(budget::longest(self.target, true, self.has_audio)))?;
      // Only x264 takes two passes the same way everywhere.
      let two_pass = name == X264;
      let on_chip = name.ends_with("_mediacodec");
      // The size and frame rate pass 1's statistics were gathered at, which
      // pass 2 can reuse at any bitrate but not at others.
      let mut analyzed = None;
      for done in 0..(if on_chip { CHIP_ATTEMPTS } else { ATTEMPTS }) {
         if done > 0 {
            job::next_try();
         }
         // A retry with the statistics at hand is pass 2 alone.
         let mut first = 0.0;
         let shape = (plan.max_short_side, plan.max_fps);
         if two_pass && analyzed != Some(shape) {
            tools.run(self.arguments(&plan, name, Some(1)), |at| {
               job::report(at / self.seconds * FIRST_PASS);
            })?;
            first = FIRST_PASS;
            analyzed = Some(shape);
         }
         tools.run(self.arguments(&plan, name, two_pass.then_some(2)), |at| {
            job::report((at / self.seconds).mul_add(1.0 - first, first));
         })?;
         let size = fs::metadata(self.output)?.len();
         if size <= self.target {
            let before = self.video.short_side;
            let side = before.min(plan.max_short_side);
            return Ok(Made {
               path:    self.output.to_owned(),
               rest:    None,
               encoder: Some(encoder),
               sides:   (before > 0).then_some((before, side)),
               rough:   plan.looks_like_kbps() < ROUGH_KBPS || side * 2 < before,
            });
         }
         plan = if two_pass {
            plan.smaller()
         } else if on_chip {
            // Zero when ffprobe couldn't tell.
            let side = match self.video.short_side {
               0 => u32::MAX,
               side => side,
            };
            plan.toward_on_chip(size, self.target, side)
         } else {
            plan.toward(size, self.target)
         }
         .ok_or(Error::TooLarge)?;
      }
      Err(Error::TooLarge)
   }

   /// ffmpeg's arguments for `plan` with the encoder `name`, for one of two
   /// passes or the only one.
   fn arguments(&self, plan: &VideoPlan, name: &str, pass: Option<u8>) -> Vec<OsString> {
      let mut args = source(self.input);
      let kbps = plan.video_kbps;
      let video = [
         "-map",
         "0:v:0",
         "-vf",
         &scale(plan.max_short_side),
         "-c:v",
         name,
         "-b:v",
         &format!("{kbps}k"),
      ];
      args.extend(video.map(OsString::from));
      args.extend(tuning(name).iter().map(OsString::from));
      if let Some(pass) = pass {
         args.extend(["-pass", &pass.to_string(), "-passlogfile"].map(OsString::from));
         // Not named after the clip: x264 adds endings of its own, and can't
         // open a path over 260 characters on Windows.
         args.push(self.output.with_file_name("pass").into());
      } else if name != "libsvtav1" {
         // One pass has to be held to its bitrate, which SVT-AV1 does by
         // itself and refuses to be told.
         let most = format!("{}k", kbps.saturating_mul(3) / 2);
         let buffer = format!("{}k", kbps.saturating_mul(2));
         args.extend(["-maxrate", &most, "-bufsize", &buffer].map(OsString::from));
      }
      if let Some(cap) = plan.max_fps {
         let most = capped(self.video.fps, cap).to_string();
         args.extend(["-fpsmax", &most, "-fps_mode", "cfr"].map(OsString::from));
      } else {
         // Left alone, the two passes keep different frames of a recording
         // whose frame rate varies.
         args.extend(["-fps_mode", "vfr"].map(OsString::from));
      }
      if pass == Some(1) {
         args.extend(["-an", "-f", "null", NULL_DEVICE].map(OsString::from));
         return args;
      }
      if plan.audio_kbps > 0 {
         let audio = [
            "-map",
            "0:a:0",
            // These bitrates can't carry surround.
            "-ac",
            "2",
            "-c:a",
            "aac",
            "-b:a",
            &format!("{}k", plan.audio_kbps),
         ];
         args.extend(audio.map(OsString::from));
      }
      if plan.codec == Codec::H265 {
         // Apple's players open no other kind.
         args.extend(["-tag:v", "hvc1"].map(OsString::from));
      }
      args.extend(NO_TAGS.map(OsString::from));
      args.extend(["-movflags", "+faststart"].map(OsString::from));
      args.push(self.output.into());
      args
   }
}

/// How the encoder `name` trades speed for quality, and the pixels it takes.
/// The software ones stay fast enough for long clips, with little loss against
/// slower presets at the same bitrate.
fn tuning(name: &str) -> &'static [&'static str] {
   match name {
      "libx265" => {
         &[
            "-preset",
            "fast",
            "-x265-params",
            "log-level=error",
            "-pix_fmt",
            "yuv420p",
         ]
      },
      "libsvtav1" => &["-preset", "8", "-pix_fmt", "yuv420p"],
      "libaom-av1" => {
         &[
            // Its better mode takes several times as long as the video plays.
            "-usage",
            "realtime",
            "-cpu-used",
            "7",
            "-row-mt",
            "1",
            "-tiles",
            "2x2",
            "-pix_fmt",
            "yuv420p",
         ]
      },
      _ if name.ends_with("_nvenc") => &["-preset", "p5", "-rc", "vbr", "-pix_fmt", "nv12"],
      _ if name.ends_with("_amf") => {
         &["-quality", "quality", "-rc", "vbr_peak", "-pix_fmt", "nv12"]
      },
      _ if name.ends_with("_mediacodec") => {
         // Without a distance, some chips make every frame a key frame.
         &["-bitrate_mode", "vbr", "-g", "250", "-pix_fmt", "nv12"]
      },
      _ if name.ends_with("_qsv") => &["-preset", "slow", "-pix_fmt", "nv12"],
      _ => &["-preset", "fast", "-pix_fmt", "yuv420p"],
   }
}

/// Scales the shorter side down to `side` at most, keeping both sides even
/// since 4:2:0 H.264 needs that.
fn scale(side: u32) -> String {
   format!(
      "scale=w='if(gte(iw,ih),-2,trunc(min(iw,{side})/2)*2)':h='if(gte(iw,ih),trunc(min(ih,\
       {side})/2)*2,-2)'"
   )
}

/// The most frames a second under `cap`: every other one, or every fourth,
/// since uneven gaps between frames look like stutter.
fn capped(fps: Option<f64>, cap: u32) -> f64 {
   let cap = f64::from(cap);
   let mut fps = fps.unwrap_or(cap);
   // A thousand is what some recordings claim, whose frames come unevenly.
   if fps > 250.0 {
      return cap;
   }
   while fps > cap + 0.5 {
      fps /= 2.0;
   }
   fps.max(1.0)
}

#[cfg(test)]
mod tests {
   use super::{
      Codec,
      Encoder,
      capped,
   };

   #[test]
   fn falls_back_to_what_works_everywhere() {
      let av1 = Encoder {
         codec: Codec::Av1,
         gpu:   true,
      };
      assert_eq!(av1.with_stand_ins(), [
         av1,
         Encoder { gpu: false, ..av1 },
         Encoder::DEFAULT
      ]);
      assert_eq!(Encoder::DEFAULT.with_stand_ins(), [Encoder::DEFAULT]);
   }

   #[test]
   fn halves_frame_rates_evenly() {
      assert_eq!(capped(Some(60.0), 30), 30.0);
      assert_eq!(capped(Some(59.94), 30), 29.97);
      assert_eq!(capped(Some(50.0), 30), 25.0);
      assert_eq!(capped(Some(120.0), 30), 30.0);
      assert_eq!(capped(Some(24.0), 30), 24.0);
      assert_eq!(capped(Some(1000.0), 30), 30.0);
      assert_eq!(capped(None, 30), 30.0);
   }
}
