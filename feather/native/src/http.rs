//! Downloads and uploads over HTTPS, reporting progress to the job.

#[cfg(any(target_os = "linux", target_os = "android"))]
mod linux;
#[cfg(windows)] mod windows;

#[cfg(any(test, target_os = "linux", target_os = "android"))]
use std::io::{
   self,
   Read,
};

#[cfg(any(target_os = "linux", target_os = "android"))]
pub use linux::{
   download,
   upload,
};
#[cfg(windows)]
pub use windows::{
   download,
   upload,
};

use crate::error::{
   Error,
   Result,
};
#[cfg(any(test, target_os = "linux", target_os = "android"))]
use crate::job;

const CHUNK: usize = 1 << 20;
/// Discord hands out signed Google Cloud Storage addresses for uploads.
const UPLOAD_HOST_SUFFIX: &str = ".storage.googleapis.com";

/// Refuses to send a file anywhere but one of Discord's upload addresses.
fn upload_host(url: &str) -> Result<()> {
   let (host, _) = split(url)?;
   if host.ends_with(UPLOAD_HOST_SUFFIX) {
      return Ok(());
   }
   Err(Error::Failed(format!(
      "{host} is not a Discord upload address"
   )))
}

/// `url`'s host and its path with the query, for https URLs only.
fn split(url: &str) -> Result<(&str, &str)> {
   let rest = url
      .strip_prefix("https://")
      .ok_or_else(|| Error::Failed("only https addresses are allowed".to_owned()))?;
   let at = rest.find('/').unwrap_or(rest.len());
   let (host, path) = rest.split_at(at);
   // Parsers disagree on where a host with anything else in it ends.
   let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-');
   if host.is_empty() || !host.bytes().all(plain) {
      return Err(Error::Failed(format!("{url} has no plain host")));
   }
   Ok((host, if path.is_empty() { "/" } else { path }))
}

#[expect(clippy::cast_precision_loss, reason = "a fraction for a progress bar")]
fn fraction(done: u64, total: u64) -> f64 {
   done as f64 / total as f64
}

/// Reads `total` bytes of `inner`, or all of it when that is 0 for unknown,
/// reporting progress and failing once the job is cancelled.
#[cfg(any(test, target_os = "linux", target_os = "android"))]
struct Tracked<R> {
   inner: R,
   done:  u64,
   total: u64,
}

#[cfg(any(test, target_os = "linux", target_os = "android"))]
impl<R: Read> Read for Tracked<R> {
   fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
      job::cancelled().map_err(|_| io::Error::other("cancelled"))?;
      if self.total == 0 {
         return self.inner.read(buffer);
      }
      let left = self.total - self.done;
      let read = (&mut self.inner).take(left).read(buffer)?;
      // Whoever was promised `total` bytes would ask for the rest forever.
      if read == 0 && left > 0 && !buffer.is_empty() {
         return Err(io::ErrorKind::UnexpectedEof.into());
      }
      self.done += read as u64;
      job::report(fraction(self.done, self.total));
      Ok(read)
   }
}

#[cfg(test)]
mod tests {
   use std::io::{
      self,
      Read,
   };

   use super::{
      Tracked,
      split,
      upload_host,
   };

   #[test]
   fn splits_https_addresses_only() {
      assert_eq!(
         split("https://example.com/a/b?c=d").ok(),
         Some(("example.com", "/a/b?c=d"))
      );
      assert_eq!(
         split("https://example.com").ok(),
         Some(("example.com", "/"))
      );
      assert!(split("http://example.com/").is_err());
      assert!(split("https://user@example.com/").is_err());
      assert!(split("https://example.com:8443/").is_err());
   }

   #[test]
   fn uploads_only_to_discords_storage() {
      assert!(
         upload_host("https://discord-attachments-uploads-prd.storage.googleapis.com/a?b=c")
            .is_ok()
      );
      assert!(upload_host("https://storage.googleapis.com.evil.example/a").is_err());
      // Some parsers end the host at these, and would go to evil.example.
      assert!(upload_host("https://evil.example?.storage.googleapis.com").is_err());
      assert!(upload_host("https://evil.example#.storage.googleapis.com").is_err());
      assert!(upload_host("https://evil.example\\.storage.googleapis.com").is_err());
      assert!(upload_host("http://x.storage.googleapis.com/a").is_err());
   }

   fn tracked(content: &[u8], total: u64) -> io::Result<Vec<u8>> {
      let mut read = Vec::new();
      Tracked {
         inner: content,
         done: 0,
         total,
      }
      .read_to_end(&mut read)?;
      Ok(read)
   }

   #[test]
   fn a_file_that_grew_is_sent_at_its_announced_size() {
      assert_eq!(tracked(b"0123456789", 4).expect("a read"), b"0123");
   }

   #[test]
   fn a_file_that_shrank_fails_at_once() {
      let err = tracked(b"0123", 10).expect_err("it is short");
      assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
   }

   #[test]
   fn an_unknown_size_reads_to_the_end() {
      assert_eq!(tracked(b"0123", 0).expect("a read"), b"0123");
   }
}
