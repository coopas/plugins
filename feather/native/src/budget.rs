//! How many bits each kind of file can spend to land under the upload limit.

/// Container overhead and encoder overshoot, so a file aimed at the target
/// lands under it on the first try.
const HEADROOM: f64 = 0.96;
/// Below this, video is too blocky to be worth sending.
const MIN_VIDEO_KBPS: u32 = 90;
/// How far retries may go under it. Encoders overshoot most at the lowest
/// bitrates, and the longest video allowed must still come out.
const MIN_RETRY_KBPS: u32 = 65;
/// What Ogg's own bookkeeping takes, whatever the bitrate.
const OGG_KBPS: u32 = 1;
/// The least sound a video gets.
const MIN_VIDEO_AUDIO_KBPS: u32 = 48;
/// Below this, video stops at 30 frames a second.
const SMOOTH_KBPS: u32 = 1000;
/// What the shorter side of a video is scaled down to, step by step.
const SIDES: [u32; 3] = [1080, 720, 480];
/// Below this, Opus speech stops being intelligible.
const MIN_AUDIO_KBPS: u32 = 16;
/// How far a retry may go under it, for the last few percent.
const MIN_RETRY_AUDIO_KBPS: u32 = 12;
/// Opus is transparent for music well before this.
const MAX_AUDIO_KBPS: u32 = 160;
/// How much less a retry spends after an encode that came out too large.
const RETRY_FACTOR: f64 = 0.92;
/// A file aimed at exactly the limit can still be refused, so compressed
/// files aim a little under it.
const MARGIN_PERCENT: u64 = 2;

/// What a compressed file aims for under an upload limit of `limit` bytes.
pub const fn target(limit: u64) -> u64 {
   limit - limit * MARGIN_PERCENT / 100
}

/// How a video is encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
   H264,
   H265,
   Av1,
}

impl Codec {
   /// How far a bit goes, in percent of what H.264 makes of it.
   const fn worth(self) -> u32 {
      match self {
         Self::H264 => 100,
         Self::H265 | Self::Av1 => 140,
      }
   }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoPlan {
   pub codec:          Codec,
   pub video_kbps:     u32,
   pub audio_kbps:     u32,
   /// The shorter side is scaled down to this, since a low bitrate looks
   /// better on fewer pixels. Capping the shorter side keeps portrait video
   /// as sharp as landscape.
   pub max_short_side: u32,
   /// At few bits, half the frames look better than twice the blocks.
   pub max_fps:        Option<u32>,
}

impl VideoPlan {
   /// A clip `seconds` long that fits in `target` bytes, or None when even
   /// the lowest bitrate doesn't fit.
   pub fn new(codec: Codec, target: u64, seconds: f64, has_audio: bool) -> Option<Self> {
      let total = kbps(target, seconds)?;
      let audio_kbps = match (has_audio, total) {
         (false, _) => 0,
         (true, ..400) => MIN_VIDEO_AUDIO_KBPS,
         (true, 400..1500) => 96,
         (true, _) => 128,
      };
      let video_kbps = total.checked_sub(audio_kbps)?;
      (video_kbps >= MIN_VIDEO_KBPS)
         .then(|| Self::with_video(codec, video_kbps, audio_kbps))
         .flatten()
   }

   /// The plan for a retry after this one came out too large.
   pub fn smaller(self) -> Option<Self> {
      Self::with_video(
         self.codec,
         scale(self.video_kbps, RETRY_FACTOR),
         self.audio_kbps,
      )
   }

   /// The plan for a retry after one came out at `size` bytes, over `target`,
   /// for encoders that miss a bitrate by more than a little.
   pub fn toward(self, size: u64, target: u64) -> Option<Self> {
      #[expect(clippy::cast_precision_loss, reason = "byte counts far below 2^52")]
      let ratio = target as f64 / size as f64;
      Self::with_video(
         self.codec,
         scale(self.video_kbps, ratio.min(1.0) * RETRY_FACTOR),
         self.audio_kbps,
      )
   }

   /// The plan for a retry after a phone's video chip came out at `size` bytes,
   /// over `target`, with a picture whose shorter side is `side`.
   ///
   /// Such a chip has a least bitrate for each size of picture, whatever it is
   /// asked for: one spends 8 Mbit/s on 1080p. Far over the target only fewer
   /// pixels help, and asking for less would waste what the smaller picture
   /// could use.
   pub fn toward_on_chip(self, size: u64, target: u64, side: u32) -> Option<Self> {
      let side = side.min(self.max_short_side);
      let fewer = SIDES.into_iter().find(|&fewer| fewer < side);
      match fewer {
         Some(max_short_side) if size > target + target / 2 => {
            Some(Self {
               max_short_side,
               ..self
            })
         },
         _ => {
            let next = self.toward(size, target)?;
            Some(Self {
               max_short_side: next.max_short_side.min(self.max_short_side),
               ..next
            })
         },
      }
   }

   /// The H.264 bitrate that would look the same.
   pub const fn looks_like_kbps(self) -> u32 {
      self.video_kbps.saturating_mul(self.codec.worth()) / 100
   }

   const fn with_video(codec: Codec, video_kbps: u32, audio_kbps: u32) -> Option<Self> {
      if video_kbps < MIN_RETRY_KBPS {
         return None;
      }
      let mut plan = Self {
         codec,
         video_kbps,
         audio_kbps,
         max_short_side: 1080,
         max_fps: None,
      };
      let looks = plan.looks_like_kbps();
      if looks < 600 {
         plan.max_short_side = 480;
      } else if looks < 1500 {
         plan.max_short_side = 720;
      }
      if looks < SMOOTH_KBPS {
         plan.max_fps = Some(30);
      }
      Some(plan)
   }
}

/// The seconds that fit in `target` bytes at the lowest quality.
pub fn longest(target: u64, has_video: bool, has_audio: bool) -> u32 {
   let least_kbps = match (has_video, has_audio) {
      (true, true) => MIN_VIDEO_KBPS + MIN_VIDEO_AUDIO_KBPS,
      (true, false) => MIN_VIDEO_KBPS,
      (false, _) => MIN_AUDIO_KBPS + OGG_KBPS,
   };
   #[expect(clippy::cast_precision_loss, reason = "byte counts far below 2^52")]
   let bits = target as f64 * 8.0 * HEADROOM;
   scale_f64(bits / 1000.0 / f64::from(least_kbps))
}

/// The Opus bitrate for audio `seconds` long that fits in `target` bytes.
pub fn audio_kbps(target: u64, seconds: f64) -> Option<u32> {
   let kbps = kbps(target, seconds)?
      .checked_sub(OGG_KBPS)?
      .min(MAX_AUDIO_KBPS);
   (kbps >= MIN_AUDIO_KBPS).then_some(kbps)
}

/// What to try after `kbps` came out at `size` bytes, over `target`.
pub fn less_audio(kbps: u32, size: u64, target: u64) -> Option<u32> {
   #[expect(clippy::cast_precision_loss, reason = "byte counts far below 2^52")]
   let ratio = target as f64 / size as f64;
   let less = scale(kbps, ratio * RETRY_FACTOR);
   (less >= MIN_RETRY_AUDIO_KBPS).then_some(less)
}

/// One WebP encode of a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageAttempt {
   /// Of each side, from the original's.
   pub scale:   f64,
   pub quality: u8,
}

impl ImageAttempt {
   pub const FIRST: Self = Self {
      scale:   1.0,
      quality: 85,
   };

   /// What to try after this attempt came out at `size` bytes, over
   /// `target`. Close to it, a lower quality is enough. Far from it, the
   /// picture shrinks at once by about what it takes, since the size follows
   /// the area: stepping down a little at a time meant a dozen slow encodes
   /// for a large animation. None once it would be too small to be useful.
   pub fn next(self, size: u64, target: u64) -> Option<Self> {
      #[expect(clippy::cast_precision_loss, reason = "byte counts far below 2^52")]
      let ratio = target as f64 / size as f64;
      if ratio >= NEAR && self.quality > MIN_QUALITY {
         return Some(Self {
            quality: self.quality.saturating_sub(10).max(MIN_QUALITY),
            ..self
         });
      }
      let scale = self.scale * ratio.sqrt() * SCALE_HEADROOM;
      (scale >= MIN_SCALE).then_some(Self {
         scale,
         quality: self.quality.min(75),
      })
   }
}

/// An encode this close to the target only needs a lower quality.
const NEAR: f64 = 0.6;
/// Below this, WebP artifacts get worse than a smaller picture.
const MIN_QUALITY: u8 = 60;
/// Aims a little under the size the area alone predicts.
const SCALE_HEADROOM: f64 = 0.95;
/// A fiftieth of each side, past which the picture says nothing anymore.
const MIN_SCALE: f64 = 0.02;

fn kbps(target: u64, seconds: f64) -> Option<u32> {
   if !seconds.is_finite() || seconds <= 0.0 {
      return None;
   }
   #[expect(clippy::cast_precision_loss, reason = "byte counts far below 2^52")]
   let kbps = target as f64 * 8.0 * HEADROOM / seconds / 1000.0;
   Some(scale_f64(kbps))
}

fn scale(kbps: u32, factor: f64) -> u32 {
   scale_f64(f64::from(kbps) * factor)
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "clamped to u32's range first"
)]
fn scale_f64(kbps: f64) -> u32 {
   kbps.clamp(0.0, f64::from(u32::MAX)) as u32
}

#[cfg(test)]
mod tests {
   use super::{
      Codec,
      ImageAttempt,
      VideoPlan,
      audio_kbps,
      less_audio,
      longest,
      target,
   };

   const MIB: u64 = 1 << 20;

   #[test]
   fn a_minute_of_video_in_ten_mib_drops_to_720p() {
      let plan = VideoPlan::new(Codec::H264, 10 * MIB, 60.0, true).expect("fits");
      assert_eq!(plan.audio_kbps, 96);
      assert_eq!(plan.video_kbps, 1246);
      assert_eq!(plan.max_short_side, 720);
   }

   #[test]
   fn a_chip_that_cant_go_lower_gets_fewer_pixels() {
      let plan = VideoPlan::new(Codec::H264, 10 * MIB, 40.0, true).expect("fits");
      assert_eq!(plan.max_short_side, 1080);
      let next = plan
         .toward_on_chip(40 * MIB, 10 * MIB, 1080)
         .expect("a retry");
      assert_eq!(next.max_short_side, 720);
      assert_eq!(next.video_kbps, plan.video_kbps);
      // Close to it, the bitrate goes down and the picture never grows back.
      let last = next
         .toward_on_chip(11 * MIB, 10 * MIB, 1080)
         .expect("a retry");
      assert_eq!(last.max_short_side, 720);
      assert!(last.video_kbps < next.video_kbps);
      // Scaling a small picture "down" to 720p would change nothing.
      let small = plan
         .toward_on_chip(40 * MIB, 10 * MIB, 720)
         .expect("a retry");
      assert_eq!(small.max_short_side, 480);
      // At the last step only the bitrate is left.
      let least = small.toward_on_chip(40 * MIB, 10 * MIB, 720);
      assert_eq!(least, small.toward(40 * MIB, 10 * MIB));
   }

   #[test]
   fn aims_two_percent_under_the_limit() {
      assert_eq!(target(10 * MIB), 10_276_045);
   }

   #[test]
   fn silent_video_spends_everything_on_the_picture() {
      let plan = VideoPlan::new(Codec::H264, 50 * MIB, 60.0, false).expect("fits");
      assert_eq!(plan.audio_kbps, 0);
      assert_eq!(plan.max_short_side, 1080);
   }

   #[test]
   fn an_hour_of_video_does_not_fit_in_ten_mib() {
      assert_eq!(VideoPlan::new(Codec::H264, 10 * MIB, 3600.0, true), None);
   }

   #[test]
   fn the_longest_video_fits_and_a_longer_one_does_not() {
      for has_audio in [true, false] {
         let most = f64::from(longest(10 * MIB, true, has_audio));
         assert!(VideoPlan::new(Codec::H264, 10 * MIB, most, has_audio).is_some());
         assert_eq!(
            VideoPlan::new(Codec::H264, 10 * MIB, most + 10.0, has_audio),
            None
         );
      }
      let most = f64::from(longest(10 * MIB, false, true));
      assert!(audio_kbps(10 * MIB, most).is_some());
      assert_eq!(audio_kbps(10 * MIB, most + 10.0), None);
   }

   #[test]
   fn only_starved_video_loses_frames() {
      let minute = VideoPlan::new(Codec::H264, 10 * MIB, 60.0, true).expect("fits");
      assert_eq!(minute.max_fps, None);
      let two = VideoPlan::new(Codec::H264, 10 * MIB, 120.0, true).expect("fits");
      assert_eq!(two.max_fps, Some(30));
   }

   #[test]
   fn retries_spend_less_until_nothing_is_left() {
      let first = VideoPlan::new(Codec::H264, 10 * MIB, 60.0, true).expect("fits");
      let second = first.smaller().expect("still fits");
      assert!(second.video_kbps < first.video_kbps);
      assert_eq!(second.audio_kbps, first.audio_kbps);
      let floor = std::iter::successors(Some(first), |plan| plan.smaller()).last();
      assert!(floor.is_some_and(|plan| plan.video_kbps >= 65));
   }

   #[test]
   fn a_better_codec_keeps_more_pixels() {
      let plan = |codec| VideoPlan::new(codec, 10 * MIB, 60.0, true).expect("fits");
      let old = plan(Codec::H264);
      assert_eq!(old.max_short_side, 720);
      for codec in [Codec::H265, Codec::Av1] {
         assert_eq!(plan(codec).video_kbps, old.video_kbps);
         assert_eq!(plan(codec).max_short_side, 1080);
      }
   }

   #[test]
   fn a_far_miss_is_made_up_for_at_once() {
      let plan = VideoPlan::new(Codec::H265, 10 * MIB, 60.0, true).expect("fits");
      let next = plan.toward(20 * MIB, 10 * MIB).expect("still fits");
      assert!(next.video_kbps < plan.video_kbps / 2);
      assert_eq!(plan.toward(9 * MIB, 10 * MIB), plan.smaller());
   }

   #[test]
   fn unknown_or_zero_duration_has_no_plan() {
      assert_eq!(VideoPlan::new(Codec::H264, 10 * MIB, 0.0, true), None);
      assert_eq!(VideoPlan::new(Codec::H264, 10 * MIB, f64::NAN, true), None);
   }

   #[test]
   fn audio_is_capped_and_floored() {
      assert_eq!(audio_kbps(100 * MIB, 60.0), Some(160));
      assert_eq!(audio_kbps(10 * MIB, 600.0), Some(133));
      assert_eq!(audio_kbps(MIB, 3600.0), None);
   }

   #[test]
   fn audio_retries_by_what_it_missed_until_it_is_noise() {
      assert_eq!(less_audio(100, 11 * MIB, 10 * MIB), Some(83));
      assert_eq!(less_audio(16, 11 * MIB, 10 * MIB), Some(13));
      assert_eq!(less_audio(13, 11 * MIB, 10 * MIB), None);
   }

   #[test]
   fn a_picture_just_over_drops_quality_first() {
      let next = ImageAttempt::FIRST
         .next(12 * MIB, 10 * MIB)
         .expect("an attempt");
      assert_eq!(next, ImageAttempt {
         scale:   1.0,
         quality: 75,
      });
   }

   #[test]
   fn a_picture_far_over_shrinks_at_once() {
      // An 83 MiB first encode for a 10 MiB target.
      let next = ImageAttempt::FIRST
         .next(83 * MIB, 10 * MIB)
         .expect("an attempt");
      assert!((next.scale - 0.33).abs() < 0.01, "scale {}", next.scale);
      assert_eq!(next.quality, 75);
   }

   #[test]
   fn at_the_lowest_quality_it_shrinks_instead() {
      let floor = ImageAttempt {
         scale:   1.0,
         quality: 60,
      };
      let next = floor.next(12 * MIB, 10 * MIB).expect("an attempt");
      assert!(next.scale < 1.0);
      assert_eq!(next.quality, 60);
   }

   #[test]
   fn gives_up_when_the_picture_would_be_a_speck() {
      assert_eq!(ImageAttempt::FIRST.next(100_000 * MIB, MIB), None);
   }
}
