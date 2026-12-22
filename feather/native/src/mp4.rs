//! How long an MP4 or MOV plays, read from its header, so one that can't fit
//! is refused before ffmpeg is downloaded for it.

use std::{
   fs::File,
   io::{
      Read,
      Seek,
      SeekFrom,
   },
   path::Path,
};

/// More boxes than any real file has side by side.
const MAX_BOXES: usize = 1000;

#[derive(Debug, PartialEq)]
pub struct Movie {
   pub seconds:   f64,
   pub has_video: bool,
   pub has_audio: bool,
}

/// None when the file isn't one of these or doesn't say.
pub fn read(path: &Path) -> Option<Movie> {
   let mut file = File::open(path).ok()?;
   let end = file.metadata().ok()?.len();
   let (start, end) = find(&mut file, *b"moov", 0, end)?;
   let mut movie = Movie {
      seconds:   seconds(&mut file, start, end)?,
      has_video: false,
      has_audio: false,
   };
   let mut at = start;
   for _ in 0..MAX_BOXES {
      let Some((start, next)) = find(&mut file, *b"trak", at, end) else {
         break;
      };
      match handler(&mut file, start, next).as_ref() {
         Some(b"vide") => movie.has_video = true,
         Some(b"soun") => movie.has_audio = true,
         _ => {},
      }
      at = next;
   }
   Some(movie)
}

/// What a track holds, like `vide`.
fn handler(file: &mut File, start: u64, end: u64) -> Option<[u8; 4]> {
   let (start, end) = find(file, *b"mdia", start, end)?;
   let (start, _) = find(file, *b"hdlr", start, end)?;
   file.seek(SeekFrom::Start(start + 8)).ok()?;
   bytes(file)
}

fn seconds(file: &mut File, start: u64, end: u64) -> Option<f64> {
   let (start, _) = find(file, *b"mvhd", start, end)?;
   file.seek(SeekFrom::Start(start)).ok()?;
   let version = bytes::<4>(file)?[0];
   let (scale, duration) = if version == 1 {
      bytes::<16>(file)?;
      let scale = u32::from_be_bytes(bytes(file)?);
      let duration = u64::from_be_bytes(bytes(file)?);
      // All ones stands for unknown.
      (scale, if duration == u64::MAX { 0 } else { duration })
   } else {
      bytes::<8>(file)?;
      let scale = u32::from_be_bytes(bytes(file)?);
      let duration = u32::from_be_bytes(bytes(file)?);
      let known = duration != u32::MAX;
      (scale, if known { duration.into() } else { 0 })
   };
   #[expect(clippy::cast_precision_loss, reason = "a length in seconds")]
   let seconds = duration as f64 / f64::from(scale);
   (seconds.is_finite() && seconds > 0.0).then_some(seconds)
}

/// Where the content of the first box called `kind` between `at` and `end`
/// starts and stops.
fn find(file: &mut File, kind: [u8; 4], mut at: u64, end: u64) -> Option<(u64, u64)> {
   for _ in 0..MAX_BOXES {
      file.seek(SeekFrom::Start(at)).ok()?;
      let size = u32::from_be_bytes(bytes(file)?);
      let found = bytes::<4>(file)?;
      let (header, size) = match size {
         // To the end of the file.
         0 => (8, end.checked_sub(at)?),
         1 => (16, u64::from_be_bytes(bytes(file)?)),
         size => (8, size.into()),
      };
      let next = at.checked_add(size.max(header))?;
      if found == kind {
         return Some((at + header, next.min(end)));
      }
      if next >= end {
         return None;
      }
      at = next;
   }
   None
}

fn bytes<const N: usize>(file: &mut File) -> Option<[u8; N]> {
   let mut read = [0; N];
   file.read_exact(&mut read).ok()?;
   Some(read)
}

#[cfg(test)]
mod tests {
   use std::fs;

   use super::Movie;

   fn atom(kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
      let size = u32::try_from(content.len() + 8).expect("a small box");
      [&size.to_be_bytes()[..], kind, content].concat()
   }

   fn read(test: &str, content: &[u8]) -> Option<Movie> {
      let path = std::env::temp_dir().join(format!("feather-{}-mp4-{test}", std::process::id()));
      fs::write(&path, content).expect("a file");
      let movie = super::read(&path);
      let _ = fs::remove_file(path);
      movie
   }

   fn header(scale: u32, duration: u32, tracks: &[&[u8; 4]]) -> Vec<u8> {
      let mut times = vec![0; 12];
      times.extend(scale.to_be_bytes());
      times.extend(duration.to_be_bytes());
      let mut content = atom(b"mvhd", &times);
      for kind in tracks {
         let handler = atom(b"hdlr", &[&[0; 8][..], *kind].concat());
         content.extend(atom(b"trak", &atom(b"mdia", &handler)));
      }
      atom(b"moov", &content)
   }

   #[test]
   fn reads_the_header_after_the_media() {
      let mut file = atom(b"ftyp", b"isom");
      // A box with a 64-bit size, as long recordings have.
      file.extend(
         [
            &1u32.to_be_bytes()[..],
            b"mdat",
            &20u64.to_be_bytes(),
            b"data",
         ]
         .concat(),
      );
      file.extend(header(1000, 90_500, &[b"soun", b"vide"]));
      assert_eq!(
         read("whole", &file),
         Some(Movie {
            seconds:   90.5,
            has_video: true,
            has_audio: true,
         })
      );
   }

   #[test]
   fn tells_sound_alone_from_video() {
      let movie = read("sound", &header(1000, 1000, &[b"soun"])).expect("a header");
      assert!(movie.has_audio && !movie.has_video);
   }

   #[test]
   fn says_nothing_about_what_it_cannot_read() {
      assert_eq!(read("empty", b""), None);
      assert_eq!(read("text", b"just some text, not a movie at all"), None);
      assert_eq!(read("zeros", &[0; 64]), None);
      assert_eq!(read("unknown", &header(1000, u32::MAX, &[])), None);
      assert_eq!(read("no-scale", &header(0, 10, &[])), None);
      let mut long = vec![1; 1];
      long.extend([0; 19]);
      long.extend(1000u32.to_be_bytes());
      long.extend(u64::MAX.to_be_bytes());
      let long = atom(b"moov", &atom(b"mvhd", &long));
      assert_eq!(read("unknown-long", &long), None);
      let whole = header(1000, 90_500, &[]);
      assert_eq!(read("cut", &whole[..whole.len() - 6]), None);
   }
}
