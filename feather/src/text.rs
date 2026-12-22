//! What the panel and the questions say. Plain functions, apart from anything
//! that needs Discord.

/// How many characters of a file's name fit in the panel.
const NAME_CHARACTERS: usize = 28;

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
   fn long_names_keep_both_ends() {
      assert_eq!(short("clip.mp4"), "clip.mp4");
      let cut = short(&format!("{}.mp4", "\u{9577}".repeat(60)));
      assert_eq!(cut.chars().count(), NAME_CHARACTERS);
      assert!(cut.ends_with(".mp4"));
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
