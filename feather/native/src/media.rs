use std::path::Path;

/// How a file gets smaller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
   /// A still or animated picture.
   Image,
   Video,
   Audio,
   /// Anything else, which only an archive can shrink.
   Other,
}

impl Kind {
   pub fn of(path: &Path) -> Self {
      let extension = path
         .extension()
         .and_then(|extension| extension.to_str())
         .map_or_else(String::new, str::to_ascii_lowercase);
      match extension.as_str() {
         "jpg" | "jpeg" | "jfif" | "png" | "apng" | "webp" | "gif" | "bmp" | "tif" | "tiff"
         | "heic" | "heif" | "avif" => Self::Image,
         "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" | "wmv" | "flv" | "3gp" | "mpg"
         | "mpeg" | "mts" | "m2ts" | "ogv" => Self::Video,
         "mp3" | "wav" | "flac" | "m4a" | "aac" | "ogg" | "opus" | "wma" | "aiff" | "aif" => {
            Self::Audio
         },
         _ => Self::Other,
      }
   }

   /// What the compressed copy of `name` is called. An archive keeps the
   /// whole name, so the file inside is recognizable from the outside.
   pub fn output_name(self, name: &str) -> String {
      let extension = match self {
         Self::Image => "webp",
         Self::Video => "mp4",
         Self::Audio => "ogg",
         Self::Other => {
            // Only something short is an extension worth keeping in sight.
            return match name.rsplit_once('.') {
               Some((stem, extension)) if extension.len() <= 16 => {
                  format!("{}.{extension}.zip", shorten(stem))
               },
               _ => format!("{}.zip", shorten(name)),
            };
         },
      };
      let stem = Path::new(name)
         .file_stem()
         .and_then(|stem| stem.to_str())
         .unwrap_or(name);
      format!("{}.{extension}", shorten(stem))
   }
}

/// `name` cut to 200 bytes: Linux stops at 255 for a whole name, and ffmpeg
/// puts endings of its own on some.
fn shorten(name: &str) -> &str {
   &name[..name.floor_char_boundary(200)]
}

/// Seconds in a Matroska `DURATION` tag like `00:01:02.345000000`, which
/// videos recorded in a browser carry in place of a container duration.
pub fn clock_seconds(clock: &str) -> Option<f64> {
   let mut parts = clock.trim().splitn(3, ':');
   let hours: f64 = parts.next()?.parse().ok()?;
   let minutes: f64 = parts.next()?.parse().ok()?;
   let seconds: f64 = parts.next()?.parse().ok()?;
   Some(hours.mul_add(3600.0, minutes.mul_add(60.0, seconds)))
}

#[cfg(test)]
mod tests {
   use std::path::Path;

   use super::{
      Kind,
      clock_seconds,
   };

   #[test]
   fn sorts_by_extension_ignoring_case() {
      assert_eq!(Kind::of(Path::new("shot.PNG")), Kind::Image);
      assert_eq!(Kind::of(Path::new("dance.gif")), Kind::Image);
      assert_eq!(Kind::of(Path::new("clip.MoV")), Kind::Video);
      assert_eq!(Kind::of(Path::new("song.flac")), Kind::Audio);
      assert_eq!(Kind::of(Path::new("saved.jfif")), Kind::Image);
      assert_eq!(Kind::of(Path::new("camera.MTS")), Kind::Video);
      assert_eq!(Kind::of(Path::new("old.mpg")), Kind::Video);
      assert_eq!(Kind::of(Path::new("report.pdf")), Kind::Other);
      assert_eq!(Kind::of(Path::new("index.ts")), Kind::Other);
      assert_eq!(Kind::of(Path::new("no_extension")), Kind::Other);
   }

   #[test]
   fn names_the_compressed_copy() {
      assert_eq!(Kind::Video.output_name("trip.final.mov"), "trip.final.mp4");
      assert_eq!(Kind::Image.output_name("dance.gif"), "dance.webp");
      assert_eq!(Kind::Other.output_name("report.pdf"), "report.pdf.zip");
   }

   #[test]
   fn shortens_names_linux_has_no_room_for() {
      let title = "長".repeat(84);
      let video = Kind::Video.output_name(&format!("{title}.mkv"));
      assert_eq!(video, format!("{}.mp4", "長".repeat(66)));
      // The file's own extension stays in sight.
      let archive = Kind::Other.output_name(&format!("{title}.log"));
      assert_eq!(archive, format!("{}.log.zip", "長".repeat(66)));
      // No extension worth keeping.
      let odd = Kind::Other.output_name(&format!("a.{}", "b".repeat(240)));
      assert_eq!(odd, format!("a.{}.zip", "b".repeat(198)));
   }

   #[test]
   fn reads_matroska_duration_tags() {
      assert_eq!(clock_seconds("00:01:02.500000000"), Some(62.5));
      assert_eq!(clock_seconds("1:00:00"), Some(3600.0));
      assert_eq!(clock_seconds("62.5"), None);
      assert_eq!(clock_seconds("garbage"), None);
   }
}
