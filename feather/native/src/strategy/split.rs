//! Cuts what no compressor gets under the limit into files that each fit.

use std::{
   fs::{
      self,
      File,
   },
   io::{
      self,
      Read,
      Write as _,
   },
   path::{
      Path,
      PathBuf,
   },
};

use serde::Serialize;
use zip::{
   ZipArchive,
   ZipWriter,
};

use super::fits;
use crate::error::{
   Error,
   Result,
};

/// Discord takes this many files in one message.
pub const MAX_PARTS: u64 = 10;
const CHUNK: usize = 1 << 20;
/// What a zip spends on an entry besides its name, extra fields and content,
/// with room for the 64-bit sizes and dates a rewrite can add.
const ENTRY_BYTES: u64 = 256;
/// What closes a zip.
const END_BYTES: u64 = 128;

/// How whoever gets the parts puts them back together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Split {
   /// Each part is a zip of its own.
   Zips,
   /// Pieces of one file, which 7-Zip and the like join.
   Pieces,
}

/// Spreads the entries of the zip `input` over zips of at most `target` bytes
/// in `dir`, named after `stem`. The entries are copied as they are, without
/// compressing them again. None when that can't be done: an entry is too large
/// by itself or encrypted, or the zip isn't one this can read.
pub fn zips(
   input: &Path,
   dir: &Path,
   stem: &str,
   target: u64,
   step: &dyn Fn(f64) -> Result<()>,
) -> Result<Option<Vec<PathBuf>>> {
   let Ok(mut source) = ZipArchive::new(File::open(input)?) else {
      return Ok(None);
   };
   let Some(sizes) = entry_sizes(&mut source) else {
      return Ok(None);
   };
   let Some(groups) = group(&sizes, target.saturating_sub(END_BYTES)) else {
      return Ok(None);
   };
   let mut paths = Vec::new();
   let mut done = 0usize;
   for (at, entries) in groups.iter().enumerate() {
      let path = dir.join(format!("{stem}-{}.zip", at + 1));
      let mut part = ZipWriter::new(File::create(&path)?);
      paths.push(path);
      let mut copied = true;
      for &entry in entries {
         #[expect(clippy::cast_precision_loss, reason = "a fraction for a progress bar")]
         step(done as f64 / sizes.len() as f64)?;
         done += 1;
         copied = source
            .by_index_raw(entry)
            .and_then(|entry| part.raw_copy_file(entry))
            .is_ok();
         if !copied {
            break;
         }
      }
      if !copied || part.finish().is_err() || !fits(&paths[at], target)? {
         for path in paths {
            let _ = fs::remove_file(path);
         }
         return Ok(None);
      }
   }
   Ok(Some(paths))
}

/// The most bytes each entry can take in a zip, None when one can't be copied.
fn entry_sizes(source: &mut ZipArchive<File>) -> Option<Vec<u64>> {
   (0..source.len())
      .map(|at| {
         let entry = source.by_index_raw(at).ok()?;
         // A copy would lose the mark that says it needs a password.
         if entry.encrypted() {
            return None;
         }
         let extra = entry.extra_data().map_or(0, <[u8]>::len);
         // Both stand in front of the content and in the list at the end. A
         // name in an old encoding grows up to threefold as UTF-8.
         let described = 2 * (entry.name_raw().len() * 3 + extra) as u64;
         entry.compressed_size().checked_add(described + ENTRY_BYTES)
      })
      .collect()
}

/// Sorts entries of `sizes` bytes into as few groups of at most `room` bytes
/// as placing the largest first gets, each group in the original order. None
/// when one has no room or there would be too many groups.
fn group(sizes: &[u64], room: u64) -> Option<Vec<Vec<usize>>> {
   let mut order = (0..sizes.len()).collect::<Vec<_>>();
   order.sort_by_key(|&at| std::cmp::Reverse(sizes[at]));
   let mut groups: Vec<(u64, Vec<usize>)> = Vec::new();
   for at in order {
      let size = sizes[at];
      if let Some((left, entries)) = groups.iter_mut().find(|(left, _)| *left >= size) {
         *left -= size;
         entries.push(at);
      } else {
         groups.push((room.checked_sub(size)?, vec![at]));
      }
   }
   if groups.is_empty() || groups.len() as u64 > MAX_PARTS {
      return None;
   }
   Some(
      groups
         .into_iter()
         .map(|(_, mut entries)| {
            entries.sort_unstable();
            entries
         })
         .collect(),
   )
}

/// Cuts `input` every `target` bytes into `<name>.001`, `<name>.002` and so on
/// in `dir`.
pub fn pieces(
   input: &Path,
   dir: &Path,
   name: &str,
   target: u64,
   step: &dyn Fn(f64) -> Result<()>,
) -> Result<Vec<PathBuf>> {
   let mut source = File::open(input)?;
   let total = source.metadata()?.len();
   if target == 0 || total.div_ceil(target) > MAX_PARTS {
      return Err(Error::TooManyParts);
   }
   let mut paths = Vec::new();
   let mut buffer = vec![0u8; CHUNK];
   let mut done = 0u64;
   while done < total {
      let path = dir.join(format!("{name}.{:03}", paths.len() + 1));
      let mut piece = File::create(&path)?;
      paths.push(path);
      let end = total.min(done + target);
      while done < end {
         #[expect(clippy::cast_precision_loss, reason = "a fraction for a progress bar")]
         step(done as f64 / total as f64)?;
         let read = (&mut source).take(end - done).read(&mut buffer)?;
         // Someone cut the file short meanwhile, and the parts wouldn't join.
         if read == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
         }
         piece.write_all(&buffer[..read])?;
         done += read as u64;
      }
   }
   Ok(paths)
}

#[cfg(test)]
mod tests {
   use super::group;

   #[test]
   fn fills_groups_and_keeps_the_order_inside() {
      assert_eq!(group(&[2, 6, 4, 8], 10), Some(vec![vec![0, 3], vec![1, 2]]));
   }

   #[test]
   fn gives_up_on_what_has_no_room() {
      assert_eq!(group(&[2, 11], 10), None);
      assert_eq!(group(&[10; 11], 10), None);
      assert_eq!(group(&[10; 10], 10).map(|groups| groups.len()), Some(10));
      assert_eq!(group(&[], 10), None);
   }
}
