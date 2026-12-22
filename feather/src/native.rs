//! Typed calls into the native library in `native/`, which picks, compresses
//! and uploads the file on threads of its own while the plugin polls it.

use crate::{
   FromJson,
   ToJson,
   sunbird::plugin::{
      host::running_on,
      native,
      types::Platform,
   },
};

/// The library, pinned by hash. Set when building, so a release and the
/// library it was built with always match.
const WINDOWS: Option<(&str, &str)> = pinned(
   option_env!("FEATHER_NATIVE_WINDOWS_X86_64_URL"),
   option_env!("FEATHER_NATIVE_WINDOWS_X86_64_SHA256"),
);
const LINUX: Option<(&str, &str)> = pinned(
   option_env!("FEATHER_NATIVE_LINUX_X86_64_URL"),
   option_env!("FEATHER_NATIVE_LINUX_X86_64_SHA256"),
);

const fn pinned(
   url: Option<&'static str>,
   sha256: Option<&'static str>,
) -> Option<(&'static str, &'static str)> {
   match (url, sha256) {
      (Some(url), Some(sha256)) => Some((url, sha256)),
      _ => None,
   }
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::FromJson)]
pub enum Phase {
   #[json(rename = "idle")]
   Idle,
   #[json(rename = "picking")]
   Picking,
   #[json(rename = "asking")]
   Asking,
   #[json(rename = "preparing")]
   Preparing,
   #[json(rename = "compressing")]
   Compressing,
   #[json(rename = "ready")]
   Ready,
   #[json(rename = "uploading")]
   Uploading,
   #[json(rename = "uploaded")]
   Uploaded,
   #[json(rename = "failed")]
   Failed,
   #[json(rename = "cancelled")]
   Cancelled,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::FromJson)]
pub enum Reason {
   #[json(rename = "too_large")]
   TooLarge,
   #[json(rename = "error")]
   Error,
}

/// The file to send.
#[derive(Clone, sunbird_sdk::FromJson)]
pub struct File {
   pub name:       String,
   pub size:       u64,
   /// The size of the picked file.
   pub original:   u64,
   /// False when the picked file already fit.
   pub compressed: bool,
   /// The shorter side of a video, before and after.
   pub sides:      Option<Vec<u64>>,
   /// Whether it lost enough quality to notice.
   pub rough:      bool,
}

/// The ffmpeg that would be downloaded.
#[derive(sunbird_sdk::FromJson)]
pub struct Download {
   pub source:    String,
   pub megabytes: u64,
}

#[derive(sunbird_sdk::FromJson)]
pub struct Status {
   pub phase:        Phase,
   /// From 0 to 1, within the try.
   pub progress:     f64,
   /// Counts from 1, up each time a result was too large.
   pub attempt:      u64,
   pub seconds_left: Option<u64>,
   /// What the picked file is called.
   pub name:         Option<String>,
   pub download:     Option<Download>,
   pub file:         Option<File>,
   pub reason:       Option<Reason>,
   pub detail:       Option<String>,
}

#[derive(sunbird_sdk::ToJson)]
struct Compress {
   limit: u64,
}

#[derive(sunbird_sdk::ToJson)]
struct Upload<'a> {
   url: &'a str,
}

#[derive(Clone, Copy)]
pub struct Library(u32);

impl Library {
   pub async fn load() -> Result<Self, String> {
      let (url, sha256) = match running_on() {
         Platform::Windows => WINDOWS,
         Platform::Linux => LINUX,
         _ => None,
      }
      .ok_or("this build has no native library")?;
      native::load(url.to_owned(), sha256.to_owned())
         .await
         .map(Self)
   }

   /// Asks for a file and starts making it fit an upload limit of `limit`
   /// bytes.
   pub fn compress(self, limit: u64) -> Result<(), String> {
      self.act("compress", &Compress { limit }.to_json())
   }

   /// Downloads ffmpeg and goes on with the picked file.
   pub fn install(self) -> Result<(), String> {
      self.act("install", "")
   }

   /// Starts sending the ready file to Discord's upload address `url`.
   pub fn upload(self, url: &str) -> Result<(), String> {
      self.act("upload", &Upload { url }.to_json())
   }

   pub fn status(self) -> Result<Status, String> {
      let reply = self
         .call("status", "")?
         .ok_or("the native library gave no status")?;
      Status::parse(&reply).ok_or_else(|| format!("unreadable status: {reply}"))
   }

   pub fn cancel(self) {
      let _ = self.call("cancel", "");
   }

   /// Forgets the finished job and deletes its compressed copy.
   pub fn reset(self) {
      let _ = self.act("reset", "");
   }

   /// Runs a step that replies only when it refuses.
   fn act(self, name: &str, arg: &str) -> Result<(), String> {
      self.call(name, arg)?.map_or(Ok(()), Err)
   }

   fn call(self, name: &str, arg: &str) -> Result<Option<String>, String> {
      let reply = native::call(self.0, name, arg.as_bytes())?;
      Ok(reply.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
   }
}
