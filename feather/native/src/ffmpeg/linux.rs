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

use liblzma::read::XzDecoder;
use tar::Archive;

use crate::error::{
   Error,
   Result,
};

/// `BtbN`'s GPL build, which has libx264, libwebp and libopus and runs on
/// glibc 2.28 or newer. The last build of each month stays up for two years, so
/// this one needs replacing before November 2028.
pub const URL: &str =
   "https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/\
    ffmpeg-n9.1-7-gb19b76de55-linux64-gpl-9.1.tar.xz";
pub const SHA256: &str = "1baa4ab43583a6c9882e7c7e61ed3bf16f8f09254c9a4265d616c30fe1fdf173";
/// What the download is saved as.
pub const ARCHIVE: &str = "download.tar.xz";
pub const FFMPEG: &str = "ffmpeg";
pub const FFPROBE: &str = "ffprobe";
/// Where ffmpeg writes what nobody reads.
pub const NULL_DEVICE: &str = "/dev/null";

pub fn command(program: &Path) -> Command {
   Command::new(program)
}

/// Puts each of `tools` where its path says, by its name in the archive.
pub fn extract(archive: &Path, tools: [&Path; 2]) -> Result<()> {
   let damaged = |err: io::Error| Error::Failed(format!("the ffmpeg download is damaged: {err}"));
   let mut found = [false; 2];
   let mut tar = Archive::new(XzDecoder::new(File::open(archive)?));
   for entry in tar.entries().map_err(damaged)? {
      let mut entry = entry.map_err(damaged)?;
      let path = entry.path().map_err(damaged)?.into_owned();
      for (target, found) in tools.iter().zip(&mut found) {
         let Some(name) = target.file_name() else {
            continue;
         };
         if path.ends_with(Path::new("bin").join(name)) {
            // Written aside and renamed once both are whole, so a half-written
            // executable never looks installed.
            let partial = target.with_extension("partial");
            let mut file = File::create(&partial)?;
            io::copy(&mut entry, &mut file).map_err(damaged)?;
            // On disk before its name is, or a power loss could leave it empty.
            file.sync_all()?;
            fs::set_permissions(&partial, Permissions::from_mode(0o755))?;
            *found = true;
         }
      }
   }
   if found != [true; 2] {
      return Err(Error::Failed(
         "the ffmpeg download lacks ffmpeg or ffprobe".to_owned(),
      ));
   }
   for target in tools {
      fs::rename(target.with_extension("partial"), target)?;
   }
   Ok(())
}

#[cfg(test)]
mod tests {
   use std::{
      fs::{
         self,
         File,
      },
      os::unix::fs::PermissionsExt,
      path::PathBuf,
   };

   use liblzma::write::XzEncoder;

   use super::{
      FFMPEG,
      FFPROBE,
      extract,
   };

   /// A folder with an archive laid out like the real one, removed on drop.
   struct Fixture {
      dir: PathBuf,
   }

   impl Fixture {
      fn new(test: &str) -> Self {
         let dir = std::env::temp_dir().join(format!("feather-{}-{test}", std::process::id()));
         fs::create_dir_all(&dir).expect("a folder");
         let file = File::create(dir.join("a.tar.xz")).expect("an archive");
         let mut tar = tar::Builder::new(XzEncoder::new(file, 6));
         for name in ["doc/ffmpeg", "bin/ffmpeg", "bin/ffprobe"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(name.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, format!("build/{name}"), name.as_bytes())
               .expect("an entry");
         }
         tar.into_inner()
            .and_then(XzEncoder::finish)
            .expect("a whole archive");
         Self { dir }
      }

      fn extract(&self) -> crate::error::Result<()> {
         extract(&self.dir.join("a.tar.xz"), [
            &self.dir.join(FFMPEG),
            &self.dir.join(FFPROBE),
         ])
      }
   }

   impl Drop for Fixture {
      fn drop(&mut self) {
         let _ = fs::remove_dir_all(&self.dir);
      }
   }

   #[test]
   fn extracts_both_tools_executable() {
      let fixture = Fixture::new("extract");
      fixture.extract().expect("both tools");
      for name in [FFMPEG, FFPROBE] {
         let path = fixture.dir.join(name);
         assert_eq!(
            fs::read_to_string(&path).expect("a tool"),
            format!("bin/{name}")
         );
         let mode = fs::metadata(&path).expect("a mode").permissions().mode();
         assert_eq!(mode & 0o111, 0o111);
      }
   }

   #[test]
   fn a_cut_archive_installs_nothing() {
      let fixture = Fixture::new("cut");
      let archive = fixture.dir.join("a.tar.xz");
      let content = fs::read(&archive).expect("the archive");
      fs::write(&archive, &content[..content.len() / 2]).expect("half of it");
      assert!(fixture.extract().is_err());
      assert!(!fixture.dir.join(FFMPEG).exists());
      assert!(!fixture.dir.join(FFPROBE).exists());
   }
}
