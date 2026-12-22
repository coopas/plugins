use std::{
   ffi::OsStr,
   fs::{
      self,
      File,
   },
   io,
   os::windows::process::CommandExt,
   path::Path,
   process::Command,
};

use crate::error::{
   Error,
   Result,
};

/// Gyan Doshi's essentials build, which has libx264, libwebp and libopus.
pub const URL: &str =
   "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip";
pub const SHA256: &str = "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd";
/// What the download is saved as.
pub const ARCHIVE: &str = "download.zip";
pub const FFMPEG: &str = "ffmpeg.exe";
pub const FFPROBE: &str = "ffprobe.exe";
/// Where ffmpeg writes what nobody reads.
pub const NULL_DEVICE: &str = "NUL";
/// Where the executables sit inside the archive.
const BIN: &str = "ffmpeg-9.1-essentials_build/bin";
/// `CREATE_NO_WINDOW`, so no console flashes over Discord.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn command(program: &Path) -> Command {
   let mut command = Command::new(program);
   command.creation_flags(CREATE_NO_WINDOW);
   command
}

/// Puts each of `tools` where its path says, by its name in the archive.
pub fn extract(archive: &Path, tools: [&Path; 2]) -> Result<()> {
   let mut zip = zip::ZipArchive::new(File::open(archive)?)
      .map_err(|err| Error::Failed(format!("the ffmpeg download is damaged: {err}")))?;
   for target in tools {
      let name = target
         .file_name()
         .and_then(OsStr::to_str)
         .unwrap_or_default();
      let mut entry = zip
         .by_name(&format!("{BIN}/{name}"))
         .map_err(|err| Error::Failed(format!("the ffmpeg download has no {name}: {err}")))?;
      // Written aside and renamed, so a half-written executable never looks
      // installed.
      let partial = target.with_extension("partial");
      let mut file = File::create(&partial)?;
      io::copy(&mut entry, &mut file)?;
      // On disk before its name is, or a power loss could leave it empty.
      file.sync_all()?;
      drop(file);
      fs::rename(&partial, target)?;
   }
   Ok(())
}
