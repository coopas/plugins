use std::{
   fs::File,
   io::{
      Read,
      Write,
   },
   path::Path,
};

use zip::{
   CompressionMethod,
   ZipWriter,
   write::SimpleFileOptions,
};

use crate::{
   error::Result,
   job,
};

const CHUNK: usize = 1 << 20;

/// `input` alone in a zip at the strongest deflate level.
pub fn compress(input: &Path, output: &Path) -> Result<()> {
   let mut source = File::open(input)?;
   let total = source.metadata()?.len();
   let name = input
      .file_name()
      .map_or_else(|| "file".into(), |name| name.to_string_lossy());
   let options = SimpleFileOptions::default()
      .compression_method(CompressionMethod::Deflated)
      .compression_level(Some(9))
      .large_file(total > u64::from(u32::MAX));
   let mut zip = ZipWriter::new(File::create(output)?);
   zip.start_file(name, options)?;
   let mut buffer = vec![0u8; CHUNK];
   let mut done = 0u64;
   loop {
      job::cancelled()?;
      let read = source.read(&mut buffer)?;
      if read == 0 {
         break;
      }
      zip.write_all(&buffer[..read])?;
      done += read as u64;
      #[expect(clippy::cast_precision_loss, reason = "a fraction for a progress bar")]
      job::report(done as f64 / total as f64);
   }
   zip.finish()?;
   Ok(())
}
