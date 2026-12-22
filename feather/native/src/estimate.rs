//! How long the running step still takes.

use std::time::Duration;

/// Before this, encoders are still starting and any guess is wild.
const SETTLED: Duration = Duration::from_secs(3);
const ENOUGH: f64 = 0.02;

/// The seconds left of a step `progress` of the way (0 to 1) after `elapsed`,
/// once that says something.
pub fn seconds_left(elapsed: Duration, progress: f64) -> Option<u32> {
   if elapsed < SETTLED || progress.is_nan() || progress < ENOUGH {
      return None;
   }
   let left = elapsed.as_secs_f64() * (1.0 - progress.min(1.0)) / progress;
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "clamped to u32's range first"
   )]
   Some(left.ceil().clamp(0.0, f64::from(u32::MAX)) as u32)
}

#[cfg(test)]
mod tests {
   use std::time::Duration;

   use super::seconds_left;

   #[test]
   fn a_quarter_done_leaves_three_times_as_long() {
      assert_eq!(seconds_left(Duration::from_secs(60), 0.25), Some(180));
      assert_eq!(seconds_left(Duration::from_secs(60), 1.0), Some(0));
   }

   #[test]
   fn does_not_guess_too_early() {
      assert_eq!(seconds_left(Duration::from_secs(1), 0.5), None);
      assert_eq!(seconds_left(Duration::from_secs(60), 0.001), None);
      assert_eq!(seconds_left(Duration::from_secs(60), f64::NAN), None);
   }
}
