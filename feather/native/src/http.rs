//! Downloads and uploads through Windows' own HTTP stack, so the system proxy
//! and certificate store apply as they do for Sunbird's own downloads.

use std::{
   ffi::c_void,
   fs::File,
   io::{
      Read,
      Write,
   },
   path::Path,
   ptr,
};

use windows_sys::Win32::Networking::WinHttp::{
   INTERNET_DEFAULT_HTTPS_PORT,
   WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
   WINHTTP_FLAG_SECURE,
   WINHTTP_QUERY_CONTENT_LENGTH,
   WINHTTP_QUERY_FLAG_NUMBER,
   WINHTTP_QUERY_STATUS_CODE,
   WinHttpCloseHandle,
   WinHttpConnect,
   WinHttpOpen,
   WinHttpOpenRequest,
   WinHttpQueryHeaders,
   WinHttpReadData,
   WinHttpReceiveResponse,
   WinHttpSendRequest,
   WinHttpSetTimeouts,
   WinHttpWriteData,
};

use crate::{
   error::{
      Error,
      Result,
   },
   job,
   wide,
};

const CHUNK: usize = 1 << 20;
/// Discord hands out signed Google Cloud Storage addresses for uploads.
const UPLOAD_HOST_SUFFIX: &str = ".storage.googleapis.com";

/// Saves `url` to `path`, reporting progress as it goes.
pub fn download(url: &str, path: &Path) -> Result<()> {
   let request = Request::open("GET", url)?;
   request.send(&[], 0)?;
   request.receive()?;
   let total = request
      .header_number(WINHTTP_QUERY_CONTENT_LENGTH)
      .unwrap_or(0);
   let mut file = File::create(path)?;
   let mut buffer = vec![0u8; CHUNK];
   let mut done = 0u64;
   loop {
      job::cancelled()?;
      let read = request.read(&mut buffer)?;
      if read == 0 {
         return Ok(());
      }
      file.write_all(&buffer[..read])?;
      done += read as u64;
      if total > 0 {
         job::report(fraction(done, total.into()));
      }
   }
}

/// Puts the file at `path` to `url`, one of Discord's upload addresses.
pub fn upload(url: &str, path: &Path) -> Result<()> {
   let (host, _) = split(url)?;
   if !host.ends_with(UPLOAD_HOST_SUFFIX) {
      return Err(Error::Failed(format!(
         "{host} is not a Discord upload address"
      )));
   }
   let mut file = File::open(path)?;
   let total = file.metadata()?.len();
   let length = u32::try_from(total)
      .map_err(|_| Error::Failed("files over 4 GiB can't be uploaded".to_owned()))?;
   let request = Request::open("PUT", url)?;
   request.send(&wide("Content-Type: application/octet-stream"), length)?;
   let mut buffer = vec![0u8; CHUNK];
   let mut done = 0u64;
   loop {
      job::cancelled()?;
      let read = file.read(&mut buffer)?;
      if read == 0 {
         break;
      }
      request.write(&buffer[..read])?;
      done += read as u64;
      job::report(fraction(done, total));
   }
   request.receive()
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

/// A handle from Windows' HTTP stack, closed on drop.
struct Handle(*mut c_void);

impl Handle {
   fn new(raw: *mut c_void, what: &str) -> Result<Self> {
      if raw.is_null() {
         return Err(failed(what));
      }
      Ok(Self(raw))
   }
}

impl Drop for Handle {
   fn drop(&mut self) {
      // SAFETY: the handle came from WinHTTP and is closed once.
      unsafe { WinHttpCloseHandle(self.0) };
   }
}

/// One request and the handles it needs, closed in reverse order.
struct Request {
   handle:   Handle,
   _connect: Handle,
   _session: Handle,
}

impl Request {
   fn open(verb: &str, url: &str) -> Result<Self> {
      let (host, path) = split(url)?;
      let agent = wide("Sunbird feather");
      // SAFETY: the agent name is NUL-terminated and WinHTTP copies it.
      let session = Handle::new(
         unsafe {
            WinHttpOpen(
               agent.as_ptr(),
               WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
               ptr::null(),
               ptr::null(),
               0,
            )
         },
         "WinHttpOpen",
      )?;
      // Generous send and receive timeouts: each covers one chunk, not the
      // file.
      // SAFETY: `session` is a live session handle.
      unsafe { WinHttpSetTimeouts(session.0, 15_000, 15_000, 60_000, 60_000) };
      let host = wide(host);
      // SAFETY: `session` is live and `host` is NUL-terminated.
      let connect = Handle::new(
         unsafe { WinHttpConnect(session.0, host.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0) },
         "WinHttpConnect",
      )?;
      let (verb, path) = (wide(verb), wide(path));
      // SAFETY: `connect` is live and both strings are NUL-terminated.
      let request = Handle::new(
         unsafe {
            WinHttpOpenRequest(
               connect.0,
               verb.as_ptr(),
               path.as_ptr(),
               ptr::null(),
               ptr::null(),
               ptr::null(),
               WINHTTP_FLAG_SECURE,
            )
         },
         "WinHttpOpenRequest",
      )?;
      Ok(Self {
         handle:   request,
         _connect: connect,
         _session: session,
      })
   }

   /// Sends the headers, `headers` being NUL-terminated wide text or empty,
   /// and announces a body of `length` bytes for [`Self::write`].
   fn send(&self, headers: &[u16], length: u32) -> Result<()> {
      let (pointer, count) = if headers.is_empty() {
         (ptr::null(), 0)
      } else {
         // -1 tells WinHTTP the headers are NUL-terminated.
         (headers.as_ptr(), u32::MAX)
      };
      // SAFETY: the request is live and `headers` outlives the call.
      let sent =
         unsafe { WinHttpSendRequest(self.handle.0, pointer, count, ptr::null(), 0, length, 0) };
      if sent == 0 {
         return Err(failed("WinHttpSendRequest"));
      }
      Ok(())
   }

   fn write(&self, mut bytes: &[u8]) -> Result<()> {
      while !bytes.is_empty() {
         let mut written = 0u32;
         let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
         // SAFETY: `bytes` holds `len` readable bytes for the call.
         let ok = unsafe {
            WinHttpWriteData(self.handle.0, bytes.as_ptr().cast(), len, &raw mut written)
         };
         if ok == 0 || written == 0 {
            return Err(failed("WinHttpWriteData"));
         }
         bytes = &bytes[written as usize..];
      }
      Ok(())
   }

   /// Waits for the reply and fails unless its status is 2xx.
   fn receive(&self) -> Result<()> {
      // SAFETY: the request is live and was sent.
      if unsafe { WinHttpReceiveResponse(self.handle.0, ptr::null_mut()) } == 0 {
         return Err(failed("WinHttpReceiveResponse"));
      }
      match self.header_number(WINHTTP_QUERY_STATUS_CODE) {
         Some(200..300) => Ok(()),
         Some(status) => Err(Error::Failed(format!("the server answered {status}"))),
         None => Err(failed("WinHttpQueryHeaders")),
      }
   }

   fn header_number(&self, header: u32) -> Option<u32> {
      let mut value = 0u32;
      let mut size = u32::try_from(size_of::<u32>()).ok()?;
      // SAFETY: `value` is a writable u32 and `size` says so.
      let ok = unsafe {
         WinHttpQueryHeaders(
            self.handle.0,
            header | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            (&raw mut value).cast(),
            &raw mut size,
            ptr::null_mut(),
         )
      };
      (ok != 0).then_some(value)
   }

   fn read(&self, buffer: &mut [u8]) -> Result<usize> {
      let mut read = 0u32;
      let len = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
      // SAFETY: `buffer` holds `len` writable bytes for the call.
      let ok = unsafe {
         WinHttpReadData(
            self.handle.0,
            buffer.as_mut_ptr().cast(),
            len,
            &raw mut read,
         )
      };
      if ok == 0 {
         return Err(failed("WinHttpReadData"));
      }
      Ok(read as usize)
   }
}

/// The last error from Windows' HTTP stack, by number: Windows has no text
/// for these codes without loading the stack's own messages, and the number
/// is what to look up.
fn failed(what: &str) -> Error {
   let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
   Error::Failed(format!("{what} failed with error {code}"))
}

#[cfg(test)]
mod tests {
   use super::split;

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
}
