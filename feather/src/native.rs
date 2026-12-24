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
const ANDROID: Option<(&str, &str)> = pinned(
   option_env!("FEATHER_NATIVE_ANDROID_ARM64_URL"),
   option_env!("FEATHER_NATIVE_ANDROID_ARM64_SHA256"),
);

/// Whether this is Discord on a phone, which has less room and other names
/// for things.
pub fn on_phone() -> bool {
   running_on() == Platform::Android
}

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
   /// Copying the picked file, on Android.
   #[json(rename = "opening")]
   Opening,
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

/// How whoever gets the parts of a split file puts them back together.
#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::FromJson)]
pub enum Split {
   /// Each part is a zip of its own.
   #[json(rename = "zips")]
   Zips,
   /// Pieces of one file, which 7-Zip and the like join.
   #[json(rename = "pieces")]
   Pieces,
}

/// One of the files a split one became.
#[derive(Clone, sunbird_sdk::FromJson)]
pub struct Part {
   pub name: String,
   pub size: u64,
}

/// What a video was encoded with.
#[derive(Clone, sunbird_sdk::FromJson)]
pub struct Used {
   pub codec: String,
   pub gpu:   bool,
}

/// The file to send.
#[derive(Clone, sunbird_sdk::FromJson)]
pub struct File {
   pub name:       String,
   /// Of all parts together.
   pub size:       u64,
   /// The size of the picked file.
   pub original:   u64,
   /// The files to send in place of one, when it had to be split.
   pub parts:      Option<Vec<Part>>,
   pub split:      Option<Split>,
   pub encoder:    Option<Used>,
   /// False when the picked file already fit.
   pub compressed: bool,
   /// The shorter side of a video, before and after.
   pub sides:      Option<Vec<u64>>,
   /// Whether it lost enough quality to notice.
   pub rough:      bool,
}

impl File {
   /// The files to send, which are its parts or just itself.
   pub fn uploads(&self) -> Vec<Part> {
      self.parts.clone().unwrap_or_else(|| {
         vec![Part {
            name: self.name.clone(),
            size: self.size,
         }]
      })
   }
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
struct Compress<'a> {
   limit: u64,
   codec: &'a str,
   gpu:   bool,
}

#[derive(sunbird_sdk::ToJson)]
struct Upload<'a> {
   urls: &'a [&'a str],
}

#[derive(Clone, Copy)]
pub struct Library(u32);

impl Library {
   pub async fn load() -> Result<Self, String> {
      let (url, sha256) = match running_on() {
         Platform::Windows => WINDOWS,
         Platform::Linux => LINUX,
         Platform::Android => ANDROID,
         _ => None,
      }
      .ok_or("this build has no native library")?;
      native::load(url.to_owned(), sha256.to_owned())
         .await
         .map(Self)
   }

   /// Asks for a file and starts making it fit an upload limit of `limit`
   /// bytes, a video in `codec` and by the graphics card with `gpu`, where that
   /// works.
   pub fn compress(self, limit: u64, codec: &str, gpu: bool) -> Result<(), String> {
      self.act("compress", &Compress { limit, codec, gpu }.to_json())
   }

   /// Downloads ffmpeg and goes on with the picked file.
   pub fn install(self) -> Result<(), String> {
      self.act("install", "")
   }

   /// Starts sending each ready file to the one of `urls` in its place,
   /// Discord's upload addresses.
   pub fn upload(self, urls: &[&str]) -> Result<(), String> {
      self.act("upload", &Upload { urls }.to_json())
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
