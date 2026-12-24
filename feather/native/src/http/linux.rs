//! An HTTPS client of our own, since Linux and Android have none to
//! count on from native code.

use std::{
   fs::File,
   io::{
      Read,
      Write,
   },
   path::Path,
   sync::Arc,
   time::Duration,
};

use rustls::crypto::ring;
use ureq::{
   Agent,
   SendBody,
   http::StatusCode,
   tls::TlsConfig,
};

use super::{
   CHUNK,
   Tracked,
   upload_host,
};
use crate::{
   error::{
      Error,
      Result,
   },
   job,
};

/// How long one read or write may take, which is also how long a cancel can go
/// unnoticed on a dead connection.
const IDLE: Duration = Duration::from_secs(30);

/// The slowest upload that isn't taken for a dead connection, in bytes a
/// second.
const SLOWEST: u64 = 64 << 10;
/// The most of an upload that the system holds after taking it from us. Android
/// goes up to this.
const HELD: u64 = 8 << 20;

/// How long an upload of `total` bytes may show no sign of life. The system
/// takes megabytes at once and sends them in its own time, so a slow connection
/// is silent until those are out.
const fn patience(total: u64) -> Duration {
   let held = if total < HELD { total } else { HELD };
   Duration::from_secs(IDLE.as_secs() + held / SLOWEST)
}

/// Saves `url` to `path`, reporting progress as it goes.
pub fn download(url: &str, path: &Path) -> Result<()> {
   fetch(&agent(true, IDLE), url, path)
}

fn fetch(agent: &Agent, url: &str, path: &Path) -> Result<()> {
   let mut response = conclude(agent.get(url).call(), job::cancelled())?;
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
   let total = path.metadata()?.len();
   send(&agent(true, patience(total)), url, path)
}

fn send(agent: &Agent, url: &str, path: &Path) -> Result<()> {
   let file = File::open(path)?;
   let total = file.metadata()?.len();
   let mut body = Tracked {
      inner: file,
      done: 0,
      total,
   };
   let sent = agent
      .put(url)
      .config()
      .max_redirects(0)
      .build()
      .header("Content-Type", "application/octet-stream")
      .header("Content-Length", total.to_string())
      .send(SendBody::from_reader(&mut body));
   check(conclude(sent, job::cancelled())?.status())
}

#[expect(
   deprecated,
   reason = "ring lacks post-quantum key exchange, but aws-lc needs a newer glibc than Discord"
)]
fn agent(https_only: bool, idle: Duration) -> Agent {
   Agent::config_builder()
      .https_only(https_only)
      .tls_config(
         TlsConfig::builder()
            .unversioned_rustls_crypto_provider(Arc::new(ring::default_provider()))
            .build(),
      )
      .http_status_as_error(false)
      .user_agent("Sunbird feather")
      .timeout_connect(Some(Duration::from_secs(15)))
      .timeout_recv_response(Some(idle.max(Duration::from_mins(1))))
      .timeout_per_read(Some(idle))
      .timeout_per_write(Some(idle))
      .build()
      .into()
}

/// A cancel often surfaces as a failed read or write, so it goes first.
fn conclude<T>(result: Result<T, ureq::Error>, cancelled: Result<()>) -> Result<T> {
   cancelled?;
   result.map_err(|err| failed(&err))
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

#[cfg(test)]
mod tests {
   use std::{
      fs,
      io::{
         Read,
         Write,
      },
      net::{
         TcpListener,
         TcpStream,
      },
      path::PathBuf,
      sync::mpsc,
      thread,
      time::Duration,
   };

   use super::{
      agent,
      conclude,
      fetch,
      patience,
      send,
   };
   use crate::error::{
      Error,
      Result,
   };

   const IDLE: Duration = Duration::from_millis(500);

   /// A server for one connection, and its address.
   fn serve(answer: impl FnOnce(TcpStream) + Send + 'static) -> String {
      let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
      let address = listener.local_addr().expect("an address");
      thread::spawn(move || answer(listener.accept().expect("a client").0));
      format!("http://{address}/")
   }

   fn file(test: &str, content: &[u8]) -> PathBuf {
      let path = std::env::temp_dir().join(format!("feather-{}-http-{test}", std::process::id()));
      fs::write(&path, content).expect("a file");
      path
   }

   /// What `work` returns, or a failed test when it hangs.
   fn soon(work: impl FnOnce() -> Result<()> + Send + 'static) -> Result<()> {
      let (done, result) = mpsc::channel();
      thread::spawn(move || done.send(work()));
      result
         .recv_timeout(Duration::from_secs(10))
         .expect("still waiting on a dead connection")
   }

   #[test]
   fn a_stalled_download_gives_up() {
      let url = serve(|mut client| {
         let _ = client.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nhalf");
         thread::sleep(Duration::from_secs(30));
      });
      let path = file("stalled-download", b"");
      assert!(soon(move || fetch(&agent(false, IDLE), &url, &path)).is_err());
   }

   #[test]
   fn a_stalled_upload_gives_up() {
      let url = serve(|client| {
         thread::sleep(Duration::from_secs(30));
         drop(client);
      });
      // More than the sockets buffer, so the write itself blocks.
      let path = file("stalled-upload", &vec![0; 32 << 20]);
      assert!(soon(move || send(&agent(false, IDLE), &url, &path)).is_err());
   }

   #[test]
   fn a_slow_upload_has_time_to_leave_the_system() {
      // 8.8 MiB, of which a phone held 8 while its Wi-Fi sent them.
      assert_eq!(patience(9_227_468).as_secs(), 158);
      assert_eq!(patience(1 << 40).as_secs(), 158);
      assert_eq!(patience(16).as_secs(), 30);
   }

   #[test]
   fn an_answer_may_take_as_long_as_the_patience() {
      let slow = |idle| {
         let url = serve(|mut client| {
            let _ = client.read(&mut [0; 4096]);
            thread::sleep(IDLE * 2);
            let _ = client.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
         });
         let path = file(&format!("slow-answer-{}", idle < IDLE * 2), b"");
         soon(move || send(&agent(false, idle), &url, &path))
      };
      assert!(slow(IDLE).is_err());
      slow(IDLE * 6).expect("an upload");
   }

   #[test]
   fn an_upload_arrives_whole_with_its_length() {
      let (heard, request) = mpsc::channel();
      let url = serve(move |mut client| {
         let mut request = Vec::new();
         let mut buffer = [0; 4096];
         while !request.ends_with(b"the end") {
            let read = client.read(&mut buffer).expect("the request");
            request.extend_from_slice(&buffer[..read]);
         }
         client
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
            .expect("an answer");
         let _ = heard.send(String::from_utf8_lossy(&request).to_lowercase());
      });
      let path = file("upload", b"up to the end");
      soon(move || send(&agent(false, IDLE), &url, &path)).expect("an upload");
      let request = request.recv().expect("the request");
      assert!(request.starts_with("put / http/1.1\r\n"), "{request}");
      assert!(request.contains("\r\ncontent-length: 13\r\n"), "{request}");
      assert!(!request.contains("transfer-encoding"), "{request}");
      assert!(request.ends_with("\r\n\r\nup to the end"), "{request}");
   }

   #[test]
   fn a_refusal_names_the_status() {
      let url = serve(|mut client| {
         let _ = client.read(&mut [0; 4096]);
         let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
      });
      let path = file("refused", b"");
      let why = soon(move || fetch(&agent(false, IDLE), &url, &path)).expect_err("a refusal");
      assert_eq!(why.to_string(), "the server answered 403");
   }

   #[test]
   fn a_cancel_outranks_the_failure_it_caused() {
      let failure = || Err::<(), _>(ureq::Error::ConnectionFailed);
      assert!(matches!(
         conclude(failure(), Err(Error::Cancelled)),
         Err(Error::Cancelled)
      ));
      assert!(matches!(conclude(failure(), Ok(())), Err(Error::Failed(_))));
   }
}
