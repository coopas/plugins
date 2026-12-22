//! Downloads and uploads over HTTPS, reporting progress to the job.

#[cfg(target_os = "linux")] mod linux;
#[cfg(windows)] mod windows;

#[cfg(target_os = "linux")]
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
   if host.is_empty() || host.contains(['@', ':']) {
      return Err(Error::Failed(format!("{url} has no plain host")));
   }
   Ok((host, if path.is_empty() { "/" } else { path }))
}

#[expect(clippy::cast_precision_loss, reason = "a fraction for a progress bar")]
fn fraction(done: u64, total: u64) -> f64 {
   done as f64 / total as f64
}

#[cfg(test)]
mod tests {
   use super::{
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
      assert!(upload_host("http://x.storage.googleapis.com/a").is_err());
   }
}
