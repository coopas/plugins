use std::{
   ffi::OsString,
   path::{
      Path,
      PathBuf,
   },
};

use super::{
   audio,
   fits,
};
use crate::{
   budget::VideoPlan,
   error::{
      Error,
      Result,
   },
   ffmpeg::{
      NULL_DEVICE,
      Tools,
   },
   job,
};

/// Encodes that came out too large get this many tries in all.
const ATTEMPTS: usize = 3;

/// Two-pass H.264 and AAC at the bitrate that fills `target`, so the result
/// lands just under it at the best quality that fits. Returns where it went:
/// a file with no picture, like an audio-only `.mp4`, becomes Opus instead.
pub fn compress(tools: &Tools, input: &Path, output: &Path, target: u64) -> Result<PathBuf> {
   let probe = tools.probe(input)?;
   if !probe.has_video {
      let audio = output.with_extension("ogg");
      audio::encode(tools, &probe, input, &audio, target)?;
      return Ok(audio);
   }
   let seconds = super::seconds(&probe)?;
   let mut plan = VideoPlan::new(target, seconds, probe.has_audio).ok_or(Error::TooLarge)?;
   // Not named after the clip: x264 adds endings of its own, and can't open a
   // path over 260 characters on Windows.
   let log = output.with_file_name("pass");
   // The short side pass 1's statistics were gathered at, which pass 2 can
   // reuse at any bitrate but not at another size.
   let mut analyzed = None;
   for _ in 0..ATTEMPTS {
      if analyzed != Some(plan.max_short_side) {
         let args = arguments(&plan, 1, input, output, &log);
         tools.run(args, |at| job::report(at / seconds * 0.5))?;
         analyzed = Some(plan.max_short_side);
      }
      let args = arguments(&plan, 2, input, output, &log);
      tools.run(args, |at| job::report((at / seconds).mul_add(0.5, 0.5)))?;
      if fits(output, target)? {
         return Ok(output.to_owned());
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

fn arguments(plan: &VideoPlan, pass: u8, input: &Path, output: &Path, log: &Path) -> Vec<OsString> {
   let mut args = vec![OsString::from("-i"), input.into()];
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
   args.extend(["-movflags", "+faststart"].map(OsString::from));
   args.push(output.into());
   args
}
