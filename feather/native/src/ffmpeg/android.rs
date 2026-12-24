use std::{
   fs::{
      self,
      File,
      Permissions,
   },
   io,
   os::unix::fs::PermissionsExt,
   path::Path,
   process::Command,
};

use zip::ZipArchive;

pub use super::unix::Running;
use super::unix::follow_discord;
use crate::error::{
   Error,
   Result,
};

/// Bytedeco's GPL build for `JavaCV`, which has libx264, libwebp and libopus
/// and runs on Android 7 or newer. Maven Central never removes a version.
pub const URL: &str = "https://repo1.maven.org/maven2/org/bytedeco/ffmpeg/8.1.2-1.5.14/\
                       ffmpeg-8.1.2-1.5.14-android-arm64-gpl.jar";
pub const SHA256: &str = "c696538ab89805d887a1aeb843cfd1fddb537b427d5bb2f7b9d6b783c2bf6982";
pub const FFMPEG_SHA256: &str = "0d274112df60a5d7eec938bb80059a0874ff32b3c9a3934153b383d58e83a812";
/// Who built it and how large the download is, for the user to agree to.
pub const SOURCE: &str = "repo1.maven.org (Bytedeco)";
pub const MEGABYTES: u32 = 26;
/// What the download is saved as.
pub const ARCHIVE: &str = "download.jar";
pub const FFMPEG: &str = "ffmpeg";
/// Where ffmpeg writes what nobody reads.
pub const NULL_DEVICE: &str = "/dev/null";

/// The archive's folder with everything that runs.
const FOLDER: &str = "lib/arm64-v8a/";
/// What ffmpeg links to. The rest of the archive is for Java.
const LIBRARIES: [&str; 7] = [
   "libavcodec.so",
   "libavdevice.so",
   "libavfilter.so",
   "libavformat.so",
   "libavutil.so",
   "libswresample.so",
   "libswscale.so",
];
/// Android's own program loader.
const LINKER: &str = "/system/bin/linker64";
/// Android 10, whose linker runs programs, and has to: apps may no longer
/// start the ones they downloaded themselves.
const LINKER_RUNS: i32 = 29;

/// Behind whatever else wants the processor, and gone once Discord is.
pub fn command(program: &Path) -> Command {
   let mut command = if api_level() >= LINKER_RUNS {
      let mut command = Command::new(LINKER);
      command.arg(program);
      command
   } else {
      Command::new(program)
   };
   if let Some(dir) = program.parent() {
      command.env("LD_LIBRARY_PATH", dir);
   }
   follow_discord(&mut command);
   command
}

/// The Android version as Android counts them, 0 when it doesn't say. libc's
/// own function for it is missing before Android 10.
fn api_level() -> i32 {
   let mut value = [0u8; libc::PROP_VALUE_MAX as usize];
   // SAFETY: the name is NUL-terminated, and a value takes `PROP_VALUE_MAX`
   // bytes at most.
   let length = unsafe {
      libc::__system_property_get(c"ro.build.version.sdk".as_ptr(), value.as_mut_ptr().cast())
   };
   usize::try_from(length)
      .ok()
      .and_then(|length| std::str::from_utf8(value.get(..length)?).ok())
      .and_then(|value| value.parse().ok())
      .unwrap_or(0)
}

/// Puts ffmpeg from `archive` at `target`, and its libraries beside it.
pub fn extract(archive: &Path, target: &Path) -> Result<()> {
   let mut archive = ZipArchive::new(File::open(archive)?).map_err(|err| damaged(&err))?;
   for library in LIBRARIES {
      unpack(&mut archive, library, &target.with_file_name(library))?;
   }
   // Last and renamed once whole, so ffmpeg is only ever there with all it
   // needs.
   let partial = target.with_extension("partial");
   unpack(&mut archive, FFMPEG, &partial)?;
   fs::set_permissions(&partial, Permissions::from_mode(0o755))?;
   fs::rename(&partial, target)?;
   Ok(())
}

fn unpack(archive: &mut ZipArchive<File>, name: &str, target: &Path) -> Result<()> {
   let mut entry = archive
      .by_name(&format!("{FOLDER}{name}"))
      .map_err(|err| damaged(&err))?;
   io::copy(&mut entry, &mut File::create(target)?)?;
   Ok(())
}

fn damaged(err: &zip::result::ZipError) -> Error {
   Error::Failed(format!("the archive is damaged: {err}"))
}

#[cfg(test)]
mod tests {
   use super::api_level;

   #[test]
   fn knows_the_android_version() {
      assert!(api_level() >= 26);
   }
}
