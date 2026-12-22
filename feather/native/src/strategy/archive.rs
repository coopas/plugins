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

use super::fits;
use crate::{
   error::{
      Error,
      Result,
   },
   job,
};

const CHUNK: usize = 1 << 20;
/// Higher levels take hundreds of megabytes of memory, inside Discord.
const XZ_LEVEL: u32 = 6;

/// `input` alone in a zip at `output`, which opens anywhere, or in an xz
/// beside it when the zip is over `target` bytes. Returns the one that fits.
/// `step` hears how far each of them is, from 0 to 1, and stops the work by
/// failing.
pub fn compress(
   input: &Path,
   output: &Path,
   target: u64,
   step: &dyn Fn(f64) -> Result<()>,
) -> Result<PathBuf> {
   if zip(input, output, target, step)? {
      return Ok(output.to_owned());
   }
   // One that can't go yet, like while a virus scanner reads it, goes with the
   // folder.
   let _ = fs::remove_file(output);
   let output = output.with_extension("xz");
   job::next_try();
   if xz(input, &output, target, step)? {
      return Ok(output);
   }
   let _ = fs::remove_file(output);
   Err(Error::TooLarge)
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
      io::Read,
      path::{
         Path,
         PathBuf,
      },
   };

   use liblzma::read::XzDecoder;
   use zip::ZipArchive;

   use super::compress;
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

      fn compress(&self, target: usize, step: &dyn Fn(f64) -> Result<()>) -> Result<PathBuf> {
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
      let output = fixture.compress(MIB, &|_| Ok(())).expect("fits");
      assert_eq!(output, fixture.out().join("report.log.zip"));
      assert_eq!(unzip(&output), content);
   }

   #[test]
   fn falls_back_to_xz_when_the_zip_is_too_large() {
      let content = noise().repeat(2);
      let target = 3 * MIB / 2;
      let fixture = Fixture::new("xz", &content);
      let output = fixture.compress(target, &|_| Ok(())).expect("fits");
      assert_eq!(output, fixture.out().join("report.log.xz"));
      assert_eq!(unxz(&output), content);
      assert!(fs::metadata(&output).expect("a size").len() <= target as u64);
      assert!(!fixture.out().join("report.log.zip").exists());
   }

   #[test]
   fn refuses_what_neither_format_shrinks_enough() {
      let fixture = Fixture::new("neither", &noise());
      let result = fixture.compress(MIB / 2, &|_| Ok(()));
      assert!(matches!(result, Err(Error::TooLarge)));
      assert_eq!(fs::read_dir(fixture.out()).expect("a folder").count(), 0);
   }

   #[test]
   fn stops_when_the_step_says_so() {
      let fixture = Fixture::new("cancel", &noise());
      let result = fixture.compress(MIB, &|_| Err(Error::Cancelled));
      assert!(matches!(result, Err(Error::Cancelled)));
   }
}
