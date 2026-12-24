//! The folders feather writes to.

#[cfg(any(test, target_os = "linux"))]
use std::ffi::OsString;
use std::{
   env,
   path::PathBuf,
};

use crate::error::{
   Error,
   Result,
};

/// Where ffmpeg goes: under Sunbird's own folder, so uninstalling Sunbird
/// removes it.
#[cfg(windows)]
pub fn data() -> Result<PathBuf> {
   if cfg!(test) {
      // Tests leave an installed feather alone.
      return Ok(env::temp_dir().join("feather-test-data"));
   }
   env::var_os("LOCALAPPDATA")
      .filter(|local| !local.is_empty())
      .map(|local| PathBuf::from(local).join("Sunbird/feather"))
      .ok_or_else(|| Error::Failed("LOCALAPPDATA is not set".to_owned()))
}

/// Where compressed files go, emptied before and after each job.
#[cfg(windows)]
#[expect(clippy::unnecessary_wraps, reason = "Linux's can fail")]
pub fn scratch() -> Result<PathBuf> {
   Ok(env::temp_dir().join("sunbird-feather"))
}

#[cfg(target_os = "linux")]
pub fn data() -> Result<PathBuf> {
   if cfg!(test) {
      // Tests leave an installed feather alone.
      return Ok(env::temp_dir().join("feather-test-data"));
   }
   linux_data(|name| env::var_os(name)).ok_or_else(|| Error::Failed("HOME is not set".to_owned()))
}

/// Where compressed files go, emptied before and after each job. Not in
/// `/tmp`, which is often kept in memory and shared with other users.
#[cfg(target_os = "linux")]
pub fn scratch() -> Result<PathBuf> {
   Ok(data()?.join("scratch"))
}

#[cfg(target_os = "android")]
static HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Keeps Sunbird's folder, which it tells the library when it loads.
#[cfg(target_os = "android")]
pub fn set_home(home: PathBuf) {
   // It stays the same for as long as Discord runs.
   let _ = HOME.set(home);
}

#[cfg(target_os = "android")]
pub fn data() -> Result<PathBuf> {
   if cfg!(test) {
      return Ok(env::temp_dir().join("feather-test-data"));
   }
   HOME
      .get()
      .map(|home| home.join("feather"))
      .ok_or_else(|| Error::Failed("Sunbird named no folder".to_owned()))
}

/// Where the picked file and compressed ones go, emptied before and after each
/// job. Not the app's cache, which Android may empty during one.
#[cfg(target_os = "android")]
pub fn scratch() -> Result<PathBuf> {
   Ok(data()?.join("scratch"))
}

/// feather's folder in Sunbird's home on Linux, which sits in Discord's data
/// folder. `var` looks up an environment variable.
#[cfg(any(test, target_os = "linux"))]
fn linux_data(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
   let path = |name| {
      var(name)
         .filter(|value| !value.is_empty())
         .map(PathBuf::from)
   };
   path("LIBDISCORD_DATA_DIR")
      .or_else(|| {
         path("XDG_DATA_HOME")
            .or_else(|| path("HOME").map(|home| home.join(".local/share")))
            .map(|data| data.join("discord-phoenix"))
      })
      .map(|data| data.join("sunbird/feather"))
}

#[cfg(test)]
mod tests {
   use std::{
      ffi::OsString,
      path::PathBuf,
   };

   use super::linux_data;

   fn with(vars: &[(&str, &str)]) -> Option<PathBuf> {
      linux_data(|name| {
         vars
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| OsString::from(value))
      })
   }

   #[test]
   fn linux_follows_sunbirds_own_folder() {
      assert_eq!(
         with(&[("LIBDISCORD_DATA_DIR", "/d"), ("HOME", "/h")]),
         Some("/d/sunbird/feather".into())
      );
      assert_eq!(
         with(&[("XDG_DATA_HOME", "/x"), ("HOME", "/h")]),
         Some("/x/discord-phoenix/sunbird/feather".into())
      );
   }

   #[test]
   fn linux_ignores_an_empty_xdg_data_home() {
      assert_eq!(
         with(&[("XDG_DATA_HOME", ""), ("HOME", "/h")]),
         Some("/h/.local/share/discord-phoenix/sunbird/feather".into())
      );
   }

   #[test]
   fn linux_without_a_home_has_no_folder() {
      assert_eq!(with(&[]), None);
      assert_eq!(with(&[("HOME", "")]), None);
   }
}
