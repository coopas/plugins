use std::{
   ffi::OsString,
   path::Path,
};

use super::{
   Made,
   audio,
   fits,
};
use crate::{
   budget::{
      self,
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
      source,
   },
   job,
};

/// Encodes that came out too large get this many tries in all.
const ATTEMPTS: usize = 3;
/// How much of the work pass 1 is, since it skips the slow decisions.
const FIRST_PASS: f64 = 0.4;
/// Below this, the loss shows at any size.
const ROUGH_KBPS: u32 = 300;

/// Two-pass H.264 and AAC at the bitrate that fills `target`, so the result
/// lands just under it at the best quality that fits. Returns where it went:
/// a file with no picture, like an audio-only `.mp4`, becomes Opus instead.
pub fn compress(tools: &Tools, input: &Path, output: &Path, target: u64) -> Result<Made> {
   let probe = tools.probe(input)?;
   let Some(video) = probe.video else {
      let audio = output.with_extension("ogg");
      return audio::encode(tools, &probe, input, &audio, target);
   };
   let seconds = super::seconds(&probe)?;
   let mut plan = VideoPlan::new(target, seconds, probe.has_audio)
      .ok_or_else(|| Error::TooLong(budget::longest(target, true, probe.has_audio)))?;
   // Not named after the clip: x264 adds endings of its own, and can't open a
   // path over 260 characters on Windows.
   let log = output.with_file_name("pass");
   // The size and frame rate pass 1's statistics were gathered at, which pass 2
   // can reuse at any bitrate but not at others.
   let mut analyzed = None;
   for done in 0..ATTEMPTS {
      if done > 0 {
         job::next_try();
      }
      // A retry with the statistics at hand is pass 2 alone.
      let mut first = 0.0;
      let shape = (plan.max_short_side, plan.max_fps);
      if analyzed != Some(shape) {
         let args = arguments(&plan, 1, video.fps, input, output, &log);
         tools.run(args, |at| job::report(at / seconds * FIRST_PASS))?;
         first = FIRST_PASS;
         analyzed = Some(shape);
      }
      let args = arguments(&plan, 2, video.fps, input, output, &log);
      tools.run(args, |at| {
         job::report((at / seconds).mul_add(1.0 - first, first))
      })?;
      if fits(output, target)? {
         let side = video.short_side.min(plan.max_short_side);
         return Ok(Made {
            path:  output.to_owned(),
            sides: (video.short_side > 0).then_some((video.short_side, side)),
            rough: plan.video_kbps < ROUGH_KBPS || side * 2 < video.short_side,
         });
      }
      plan = plan.smaller().ok_or(Error::TooLarge)?;
   }
   Err(Error::TooLarge)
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

fn arguments(
   plan: &VideoPlan,
   pass: u8,
   fps: Option<f64>,
   input: &Path,
   output: &Path,
   log: &Path,
) -> Vec<OsString> {
   let mut args = source(input);
   let video = [
      "-map",
      "0:v:0",
      "-vf",
      &scale(plan.max_short_side),
      "-c:v",
      "libx264",
      // Fast enough for long clips, with little loss against slower presets at
      // the same bitrate.
      "-preset",
      "fast",
      "-pix_fmt",
      "yuv420p",
      "-b:v",
      &format!("{}k", plan.video_kbps),
      "-pass",
      &pass.to_string(),
      "-passlogfile",
   ]
   .map(OsString::from);
   args.extend(video);
   args.push(log.into());
   if let Some(cap) = plan.max_fps {
      let most = capped(fps, cap).to_string();
      args.extend(["-fpsmax", &most, "-fps_mode", "cfr"].map(OsString::from));
   } else {
      // Left alone, the two passes keep different frames of a recording whose
      // frame rate varies.
      args.extend(["-fps_mode", "vfr"].map(OsString::from));
   }
   if pass == 1 {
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
   args.extend(NO_TAGS.map(OsString::from));
   args.extend(["-movflags", "+faststart"].map(OsString::from));
   args.push(output.into());
   args
}

#[cfg(test)]
mod tests {
   use super::capped;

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
