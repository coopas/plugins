//! What the panel and the questions say. Plain functions, apart from anything
//! that needs Discord.

/// How many characters of a file's name fit in the panel.
const NAME_CHARACTERS: usize = 28;
/// How many blocks a bar drawn as text has, which fit a narrow phone.
const BLOCKS: usize = 16;

pub fn megabytes(bytes: u64) -> String {
   #[expect(clippy::cast_precision_loss, reason = "shown to one decimal")]
   let mib = bytes as f64 / f64::from(1u32 << 20);
   if mib < 0.1 {
      return format!("{} KiB", bytes.div_ceil(1024));
   }
   format!("{mib:.1} MiB")
}

pub fn time_left(seconds: u64) -> String {
   // Rounded up, since a guess to the second only jumps around.
   let minutes = seconds.div_ceil(60);
   match minutes {
      0 | 1 => "under a minute left".to_owned(),
      2..60 => format!("about {minutes} min left"),
      _ => format!("about {} h {} min left", minutes / 60, minutes % 60),
   }
}

/// A progress bar in text, with `percent` and the time `left` beside it.
pub fn gauge(value: f32, percent: &str, left: &str) -> String {
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_precision_loss,
      clippy::cast_sign_loss,
      reason = "a few blocks"
   )]
   let full = (value.clamp(0.0, 1.0) * BLOCKS as f32).round() as usize;
   let bar = format!(
      "{}{} {percent}",
      "\u{2588}".repeat(full),
      "\u{2591}".repeat(BLOCKS - full)
   );
   if left.is_empty() {
      bar
   } else {
      format!("{bar}\n{left}")
   }
}

/// `name` cut in the middle, so its extension stays in sight.
pub fn short(name: &str) -> String {
   let characters = name.chars().collect::<Vec<_>>();
   if characters.len() <= NAME_CHARACTERS {
      return name.to_owned();
   }
   let end = NAME_CHARACTERS / 3;
   let start = NAME_CHARACTERS - end - 1;
   let head = characters[..start].iter().collect::<String>();
   let tail = characters[characters.len() - end..]
      .iter()
      .collect::<String>();
   format!("{head}\u{2026}{tail}")
}

/// What a video was encoded with, `used` as its codec and whether the graphics
/// card did it, when that is worth a line. `wanted` is what was asked for. A
/// `phone` has a video chip instead of the card.
pub fn encoder(wanted: (&str, bool), used: (&str, bool), phone: bool) -> Option<String> {
   let codec = match used.0 {
      "h265" => "H.265",
      "av1" => "AV1",
      _ => "H.264",
   };
   let by = if used.1 && phone {
      "the phone's video chip"
   } else if used.1 {
      "the graphics card"
   } else {
      "the processor"
   };
   let mut line = if used == wanted {
      if used == ("h264", false) {
         return None;
      }
      format!("Encoded in {codec} by {by}.")
   } else {
      format!("What you chose doesn't work here, so it is encoded in {codec} by {by}.")
   };
   if used.0 != "h264" {
      line.push_str(" Some devices can't play that inside Discord.");
   }
   Some(line)
}

/// What sending a file of `original` bytes in `parts` files means, one line
/// each. `alone` says that each of them opens without the others.
pub fn split(original: u64, limit: u64, parts: usize, alone: bool) -> Vec<String> {
   let how = if alone {
      format!("It will be sent as {parts} zips. Each one opens on its own.")
   } else {
      format!(
         "It will be sent in {parts} pieces. Whoever gets it has to download all of them and open \
          the .001 one with 7-Zip or a similar program."
      )
   };
   vec![
      format!("{} in {parts} files", megabytes(original)),
      format!(
         "It doesn't fit your {} upload limit, even compressed.",
         megabytes(limit)
      ),
      how,
   ]
}

/// What happened to a file, one line each.
pub fn result(original: u64, size: u64, sides: Option<(u64, u64)>, rough: bool) -> Vec<String> {
   let mut lines = vec![format!(
      "{} \u{2192} {}",
      megabytes(original),
      megabytes(size)
   )];
   if let Some((before, after)) = sides
      && after < before
   {
      lines.push(format!("Resolution: {before}p \u{2192} {after}p"));
   }
   if rough {
      lines.push(
         "It lost visible quality to fit. A shorter or smaller file would come out better."
            .to_owned(),
      );
   }
   lines
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn sizes_read_well() {
      assert_eq!(megabytes(10 << 20), "10.0 MiB");
      assert_eq!(megabytes(2000), "2 KiB");
   }

   #[test]
   fn time_is_rounded_up() {
      assert_eq!(time_left(5), "under a minute left");
      assert_eq!(time_left(61), "about 2 min left");
      assert_eq!(time_left(3600), "about 1 h 0 min left");
   }

   #[test]
   fn a_bar_fills_as_it_goes() {
      let half = gauge(0.5, "50%", "under a minute left");
      assert_eq!(half.matches('\u{2588}').count(), BLOCKS / 2);
      assert!(half.ends_with("50%\nunder a minute left"));
      assert!(!gauge(2.0, "100%", "").contains('\u{2591}'));
   }

   #[test]
   fn long_names_keep_both_ends() {
      assert_eq!(short("clip.mp4"), "clip.mp4");
      let cut = short(&format!("{}.mp4", "\u{9577}".repeat(60)));
      assert_eq!(cut.chars().count(), NAME_CHARACTERS);
      assert!(cut.ends_with(".mp4"));
   }

   #[test]
   fn says_what_encoded_a_video() {
      assert_eq!(encoder(("h264", false), ("h264", false), false), None);
      assert_eq!(
         encoder(("h264", true), ("h264", true), false).as_deref(),
         Some("Encoded in H.264 by the graphics card.")
      );
      assert_eq!(
         encoder(("h264", true), ("h264", true), true).as_deref(),
         Some("Encoded in H.264 by the phone's video chip.")
      );
      assert_eq!(
         encoder(("av1", true), ("h264", false), false).as_deref(),
         Some("What you chose doesn't work here, so it is encoded in H.264 by the processor.")
      );
      assert!(
         encoder(("h265", false), ("h265", false), false)
            .is_some_and(|line| line.contains("can't play"))
      );
   }

   #[test]
   fn says_what_a_split_file_takes_to_open() {
      let zips = split(52 << 20, 20 << 20, 3, true);
      assert_eq!(zips[0], "52.0 MiB in 3 files");
      assert_eq!(
         zips[1],
         "It doesn't fit your 20.0 MiB upload limit, even compressed."
      );
      assert!(zips[2].contains("opens on its own"));
      assert!(split(52 << 20, 20 << 20, 3, false)[2].contains("7-Zip"));
   }

   #[test]
   fn says_what_a_file_lost() {
      let lines = result(120 << 20, 9 << 20, Some((1080, 480)), true);
      assert_eq!(lines[0], "120.0 MiB \u{2192} 9.0 MiB");
      assert_eq!(lines[1], "Resolution: 1080p \u{2192} 480p");
      assert_eq!(lines.len(), 3);
      assert_eq!(result(2 << 20, 1 << 20, Some((720, 720)), false).len(), 1);
   }
}
