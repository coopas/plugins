use std::{
   fs::{
      self,
      File,
   },
   io::{
      Read,
      Write,
   },
   path::{
      Path,
      PathBuf,
   },
};

use liblzma::write::XzEncoder;
use zip::{
   CompressionMethod,
   ZipWriter,
   write::SimpleFileOptions,
};

use super::{
   fits,
   split::{
      self,
      Split,
   },
};
use crate::{
   error::Result,
   job,
};

const CHUNK: usize = 1 << 20;
/// Higher levels take hundreds of megabytes of memory, inside Discord.
const XZ_LEVEL: u32 = 6;

/// `input` alone in a zip at `output`, which opens anywhere, or in an xz
/// beside it when the zip is over `target` bytes. When neither fits, what
/// `split` cuts it into, up to a message's worth. `step` hears how far each of
/// them is, from 0 to 1, and stops the work by failing.
pub fn compress(
   input: &Path,
   output: &Path,
   target: u64,
   step: &dyn Fn(f64) -> Result<()>,
) -> Result<(Vec<PathBuf>, Option<Split>)> {
   let is_zip = input
      .extension()
      .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"));
   // One over the target is still the smaller thing to cut, unless `input` is
   // a zip already.
   let most = if is_zip {
      target
   } else {
      target.saturating_mul(split::MAX_PARTS)
   };
   let zipped = zip(input, output, most, step)?;
   if zipped && fits(output, target)? {
      return Ok((vec![output.to_owned()], None));
   }
   if !zipped {
      // One that can't go yet, like while a virus scanner reads it, goes with
      // the folder.
      let _ = fs::remove_file(output);
   }
   let packed = output.with_extension("xz");
   job::next_try();
   if xz(input, &packed, target, step)? {
      let _ = fs::remove_file(output);
      return Ok((vec![packed], None));
   }
   let _ = fs::remove_file(packed);
   job::next_try();
   let dir = output.parent().unwrap_or_else(|| Path::new(""));
   // `output` is named after the whole input, with `.zip` behind it.
   let name = output
      .file_stem()
      .map_or_else(|| "file".into(), |name| name.to_string_lossy());
   if is_zip {
      let stem = Path::new(&*name)
         .file_stem()
         .map_or_else(|| "file".into(), |stem| stem.to_string_lossy());
      if let Some(paths) = split::zips(input, dir, &stem, target, step)? {
         return Ok((paths, Some(Split::Zips)));
      }
   }
   let parts = if zipped && fs::metadata(output)?.len() < fs::metadata(input)?.len() {
      split::pieces(output, dir, &format!("{name}.zip"), target, step)?
   } else {
      split::pieces(input, dir, &name, target, step)?
   };
   let _ = fs::remove_file(output);
   Ok((parts, Some(Split::Pieces)))
}

/// Whether `input` fits in `target` bytes at the strongest deflate level.
fn zip(input: &Path, output: &Path, target: u64, step: &dyn Fn(f64) -> Result<()>) -> Result<bool> {
   let name = input
      .file_name()
      .map_or_else(|| "file".into(), |name| name.to_string_lossy());
   let options = SimpleFileOptions::default()
      .compression_method(CompressionMethod::Deflated)
      .compression_level(Some(9))
      .large_file(fs::metadata(input)?.len() > u64::from(u32::MAX));
   let mut zip = ZipWriter::new(File::create(output)?);
   zip.start_file(name, options)?;
   if !copy(input, &mut zip, output, target, step)? {
      return Ok(false);
   }
   zip.finish()?;
   fits(output, target)
}

/// Whether `input` fits in `target` bytes as xz.
fn xz(input: &Path, output: &Path, target: u64, step: &dyn Fn(f64) -> Result<()>) -> Result<bool> {
   let mut xz = XzEncoder::new(File::create(output)?, XZ_LEVEL);
   if !copy(input, &mut xz, output, target, step)? {
      return Ok(false);
   }
   xz.finish()?;
   fits(output, target)
}

/// Feeds `input` to `encoder`, which writes to `output`. False once that is
/// over `target`, since the rest would only make it larger.
fn copy(
   input: &Path,
   encoder: &mut impl Write,
   output: &Path,
   target: u64,
   step: &dyn Fn(f64) -> Result<()>,
) -> Result<bool> {
   let mut source = File::open(input)?;
   let total = source.metadata()?.len();
   let mut buffer = vec![0u8; CHUNK];
   let mut done = 0u64;
   loop {
      #[expect(clippy::cast_precision_loss, reason = "a fraction for a progress bar")]
      step(done as f64 / total as f64)?;
      let read = source.read(&mut buffer)?;
      if read == 0 {
         return Ok(true);
      }
      encoder.write_all(&buffer[..read])?;
      if !fits(output, target)? {
         return Ok(false);
      }
      done += read as u64;
   }
}

#[cfg(test)]
mod tests {
   use std::{
      fs::{
         self,
         File,
      },
      io::{
         Read,
         Write as _,
      },
      path::{
         Path,
         PathBuf,
      },
   };

   use liblzma::read::XzDecoder;
   use zip::{
      CompressionMethod,
      ZipArchive,
      ZipWriter,
      write::SimpleFileOptions,
   };

   use super::{
      Split,
      compress,
   };
   use crate::error::{
      Error,
      Result,
   };

   const MIB: usize = 1 << 20;

   /// A fresh folder holding `report.log`, removed on drop.
   struct Fixture {
      dir: PathBuf,
   }

   impl Fixture {
      fn new(test: &str, content: &[u8]) -> Self {
         let dir = std::env::temp_dir().join(format!("feather-{}-{test}", std::process::id()));
         fs::create_dir_all(dir.join("out")).expect("a folder");
         fs::write(dir.join("report.log"), content).expect("an input");
         Self { dir }
      }

      fn out(&self) -> PathBuf {
         self.dir.join("out")
      }

      fn compress(
         &self,
         target: usize,
         step: &dyn Fn(f64) -> Result<()>,
      ) -> Result<(Vec<PathBuf>, Option<Split>)> {
         compress(
            &self.dir.join("report.log"),
            &self.out().join("report.log.zip"),
            target as u64,
            step,
         )
      }
   }

   impl Drop for Fixture {
      fn drop(&mut self) {
         let _ = fs::remove_dir_all(&self.dir);
      }
   }

   /// A MiB no compressor shrinks. Twice in a row, only xz notices: deflate
   /// looks back 32 KiB.
   fn noise() -> Vec<u8> {
      let mut state = 0x2545_F491_4F6C_DD1D_u64;
      (0..MIB)
         .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[3]
         })
         .collect()
   }

   fn unzip(path: &Path) -> Vec<u8> {
      let mut zip = ZipArchive::new(File::open(path).expect("a zip")).expect("a zip");
      let mut content = Vec::new();
      zip.by_name("report.log")
         .expect("the file by its name")
         .read_to_end(&mut content)
         .expect("its content");
      content
   }

   fn unxz(path: &Path) -> Vec<u8> {
      let mut content = Vec::new();
      XzDecoder::new(File::open(path).expect("an xz"))
         .read_to_end(&mut content)
         .expect("its content");
      content
   }

   #[test]
   fn keeps_the_zip_when_it_fits() {
      let content = vec![0; 4 * MIB];
      let fixture = Fixture::new("zip", &content);
      let (outputs, split) = fixture.compress(MIB, &|_| Ok(())).expect("fits");
      assert_eq!(split, None);
      let [output] = &outputs[..] else {
         panic!("{outputs:?}")
      };
      assert_eq!(*output, fixture.out().join("report.log.zip"));
      assert_eq!(unzip(output), content);
   }

   #[test]
   fn falls_back_to_xz_when_the_zip_is_too_large() {
      let content = noise().repeat(2);
      let target = 3 * MIB / 2;
      let fixture = Fixture::new("xz", &content);
      let (outputs, split) = fixture.compress(target, &|_| Ok(())).expect("fits");
      assert_eq!(split, None);
      let [output] = &outputs[..] else {
         panic!("{outputs:?}")
      };
      assert_eq!(*output, fixture.out().join("report.log.xz"));
      assert_eq!(unxz(output), content);
      assert!(fs::metadata(output).expect("a size").len() <= target as u64);
      assert!(!fixture.out().join("report.log.zip").exists());
   }

   /// The content of `parts` one after another, each at most `target` bytes.
   fn joined(parts: &[PathBuf], target: usize) -> Vec<u8> {
      parts
         .iter()
         .flat_map(|part| {
            let content = fs::read(part).expect("a part");
            assert!(!content.is_empty() && content.len() <= target);
            content
         })
         .collect()
   }

   fn names(parts: &[PathBuf]) -> Vec<String> {
      parts
         .iter()
         .filter_map(|part| Some(part.file_name()?.to_string_lossy().into_owned()))
         .collect()
   }

   #[test]
   fn cuts_what_neither_format_shrinks_enough() {
      let content = noise();
      let fixture = Fixture::new("cut", &content);
      let (parts, split) = fixture.compress(MIB / 2, &|_| Ok(())).expect("parts");
      assert_eq!(split, Some(Split::Pieces));
      assert_eq!(names(&parts), ["report.log.001", "report.log.002"]);
      assert_eq!(joined(&parts, MIB / 2), content);
      assert_eq!(fs::read_dir(fixture.out()).expect("a folder").count(), 2);
   }

   #[test]
   fn cuts_the_zip_when_that_is_smaller() {
      let content = [noise(), vec![0; 8 * MIB]].concat();
      let fixture = Fixture::new("cut-zip", &content);
      let (parts, split) = fixture.compress(MIB / 2, &|_| Ok(())).expect("parts");
      assert_eq!(split, Some(Split::Pieces));
      assert_eq!(names(&parts)[0], "report.log.zip.001");
      assert_eq!(parts.len(), 3);
      let whole = fixture.dir.join("whole.zip");
      fs::write(&whole, joined(&parts, MIB / 2)).expect("a file");
      assert_eq!(unzip(&whole), content);
   }

   #[test]
   fn refuses_more_parts_than_a_message_takes() {
      let fixture = Fixture::new("many", &noise());
      let result = fixture.compress(MIB / 11, &|_| Ok(()));
      assert!(matches!(result, Err(Error::TooManyParts)));
   }

   /// The noise in the file at `at` of ones of `sizes`, none like another's.
   fn photo(sizes: &[usize], at: usize) -> Vec<u8> {
      let start = sizes[..at].iter().sum::<usize>();
      noise()[start..start + sizes[at]].to_vec()
   }

   /// `photos.zip` holding a file of noise for each of `sizes`, stored.
   fn photos(fixture: &Fixture, sizes: &[usize]) -> PathBuf {
      let path = fixture.dir.join("photos.zip");
      let mut zip = ZipWriter::new(File::create(&path).expect("a zip"));
      let options = SimpleFileOptions::default()
         .compression_method(CompressionMethod::Stored)
         .unix_permissions(0o640);
      zip.add_directory("caf\u{e9}", options).expect("a folder");
      for at in 0..sizes.len() {
         zip.start_file(format!("caf\u{e9}/{at}.jpg"), options)
            .expect("an entry");
         zip.write_all(&photo(sizes, at)).expect("its content");
      }
      zip.finish().expect("a zip");
      path
   }

   #[test]
   fn spreads_a_zip_over_zips_that_open_alone() {
      let fixture = Fixture::new("spread", b"");
      let sizes = [300_000, 200_000, 300_000, 150_000];
      let input = photos(&fixture, &sizes);
      let output = fixture.out().join("photos.zip.zip");
      let (parts, split) = compress(&input, &output, 520_000, &|_| Ok(())).expect("parts");
      assert_eq!(split, Some(Split::Zips));
      assert_eq!(names(&parts), ["photos-1.zip", "photos-2.zip"]);
      let mut found = Vec::new();
      for part in &parts {
         assert!(fs::metadata(part).expect("a size").len() <= 520_000);
         let mut zip = ZipArchive::new(File::open(part).expect("a zip")).expect("a zip");
         for at in 0..zip.len() {
            let mut entry = zip.by_index(at).expect("an entry");
            let mut content = Vec::new();
            // Checks the CRC too.
            entry.read_to_end(&mut content).expect("its content");
            if entry.is_file() {
               assert_eq!(entry.unix_mode().map(|mode| mode & 0o777), Some(0o640));
               found.push((entry.name().to_owned(), content));
            }
         }
      }
      found.sort();
      assert_eq!(found.len(), sizes.len());
      for (at, (name, content)) in found.iter().enumerate() {
         assert_eq!(*name, format!("caf\u{e9}/{at}.jpg"));
         assert_eq!(*content, photo(&sizes, at));
      }
   }

   #[test]
   fn cuts_a_zip_whose_file_is_too_large_alone() {
      let fixture = Fixture::new("lone", b"");
      let input = photos(&fixture, &[900_000, 1000]);
      let output = fixture.out().join("photos.zip.zip");
      let (parts, split) = compress(&input, &output, 520_000, &|_| Ok(())).expect("parts");
      assert_eq!(split, Some(Split::Pieces));
      assert_eq!(names(&parts), ["photos.zip.001", "photos.zip.002"]);
      assert_eq!(joined(&parts, 520_000), fs::read(input).expect("the zip"));
   }

   #[test]
   fn cuts_what_only_claims_to_be_a_zip() {
      let fixture = Fixture::new("fake", b"");
      let input = fixture.dir.join("photos.zip");
      fs::write(&input, noise()).expect("a file");
      let output = fixture.out().join("photos.zip.zip");
      let (parts, split) = compress(&input, &output, (MIB / 2) as u64, &|_| Ok(())).expect("parts");
      assert_eq!(split, Some(Split::Pieces));
      assert_eq!(joined(&parts, MIB / 2), noise());
   }

   #[test]
   fn stops_when_the_step_says_so() {
      let fixture = Fixture::new("cancel", &noise());
      let result = fixture.compress(MIB, &|_| Err(Error::Cancelled));
      assert!(matches!(result, Err(Error::Cancelled)));
   }
}
