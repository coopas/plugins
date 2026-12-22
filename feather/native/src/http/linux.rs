//! An HTTPS client of our own, since Linux has none to count on.

use std::{
   fs::File,
   io::{
      self,
      Read,
      Write,
   },
   path::Path,
   time::Duration,
};

use ureq::{
   Agent,
   SendBody,
   http::StatusCode,
};

use super::{
   CHUNK,
   fraction,
   upload_host,
};
use crate::{
   error::{
      Error,
      Result,
   },
   job,
};

/// For a whole file, so a connection that went dead ends at some point.
const BODY_TIMEOUT: Duration = Duration::from_mins(30);

/// Saves `url` to `path`, reporting progress as it goes.
pub fn download(url: &str, path: &Path) -> Result<()> {
   let mut response = agent().get(url).call().map_err(|err| failed(&err))?;
   check(response.status())?;
   let total = response.body().content_length().unwrap_or(0);
   let mut body = Tracked {
      inner: response.body_mut().as_reader(),
      done: 0,
      total,
   };
   let mut file = File::create(path)?;
   let mut buffer = vec![0u8; CHUNK];
   loop {
      let read = body.read(&mut buffer);
      job::cancelled()?;
      match read? {
         0 => return Ok(()),
         read => file.write_all(&buffer[..read])?,
      }
   }
}

/// Puts the file at `path` to `url`, one of Discord's upload addresses.
pub fn upload(url: &str, path: &Path) -> Result<()> {
   upload_host(url)?;
   let file = File::open(path)?;
   let total = file.metadata()?.len();
   let mut body = Tracked {
      inner: file,
      done: 0,
      total,
   };
   let sent = agent()
      .put(url)
      .config()
      .max_redirects(0)
      .build()
      .header("Content-Type", "application/octet-stream")
      .header("Content-Length", total.to_string())
      .send(SendBody::from_reader(&mut body));
   // A cancel surfaces as a failed read of the file.
   job::cancelled()?;
   check(sent.map_err(|err| failed(&err))?.status())
}

fn agent() -> Agent {
   Agent::config_builder()
      .https_only(true)
      .http_status_as_error(false)
      .user_agent("Sunbird feather")
      .timeout_connect(Some(Duration::from_secs(15)))
      .timeout_recv_response(Some(Duration::from_mins(1)))
      .timeout_send_body(Some(BODY_TIMEOUT))
      .timeout_recv_body(Some(BODY_TIMEOUT))
      .build()
      .into()
}

fn check(status: StatusCode) -> Result<()> {
   if status.is_success() {
      return Ok(());
   }
   Err(Error::Failed(format!(
      "the server answered {}",
      status.as_u16()
   )))
}

fn failed(err: &ureq::Error) -> Error {
   Error::Failed(format!("the connection failed: {err}"))
}

/// Reports how much of `inner` was read, and fails once the job is cancelled.
struct Tracked<R> {
   inner: R,
   done:  u64,
   total: u64,
}

impl<R: Read> Read for Tracked<R> {
   fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
      job::cancelled().map_err(|_| io::Error::other("cancelled"))?;
      let read = self.inner.read(buffer)?;
      self.done += read as u64;
      if self.total > 0 {
         job::report(fraction(self.done, self.total));
      }
      Ok(read)
   }
}
