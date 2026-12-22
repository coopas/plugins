use std::{
   fs::{
      self,
      File,
      Permissions,
   },
   io,
   os::unix::{
      fs::PermissionsExt,
      process::CommandExt,
   },
   path::Path,
   process::{
      Child,
      Command,
   },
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
pub const FFMPEG_SHA256: &str = "91e5b1045b9cd1f7d5449307f5b10d4a1a149ddd750af1ce1402127463c1c3e2";
/// Who built it and how large the download is, for the user to agree to.
pub const SOURCE: &str = "github.com/BtbN";
pub const MEGABYTES: u32 = 65;
/// What the download is saved as.
pub const ARCHIVE: &str = "download.tar.xz";
pub const FFMPEG: &str = "ffmpeg";
/// Where ffmpeg writes what nobody reads.
pub const NULL_DEVICE: &str = "/dev/null";
/// How far ffmpeg steps back for a game or a call, out of 19.
const NICENESS: libc::c_int = 10;

/// Behind whatever else wants the processor, and gone once Discord is.
pub fn command(program: &Path) -> Command {
   let mut command = Command::new(program);
   // SAFETY: both calls are plain system calls, safe between fork and exec, and
   // take no pointers. Neither failing is worth stopping for.
   unsafe {
      command.pre_exec(|| {
         libc::nice(NICENESS);
         libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
         Ok(())
      });
   }
   command
}

/// A program that ends when the thread that started it does.
pub struct Running {
   pub process: Child,
}

impl Running {
   pub fn start(command: &mut Command) -> io::Result<Self> {
      command.spawn().map(|process| Self { process })
   }

   pub fn kill(&mut self) {
      // It may have just exited on its own, which is just as good.
      let _ = self.process.kill();
   }
}

/// Puts ffmpeg from `archive` at `target`.
pub fn extract(archive: &Path, target: &Path) -> Result<()> {
   let damaged = |err: io::Error| Error::Failed(format!("the archive is damaged: {err}"));
   let mut tar = Archive::new(XzDecoder::new(File::open(archive)?));
   for entry in tar.entries().map_err(damaged)? {
      let mut entry = entry.map_err(damaged)?;
      if !entry.path().map_err(damaged)?.ends_with("bin/ffmpeg") {
         continue;
      }
      // Written aside and renamed once whole, so a half-written executable
      // never looks installed.
      let partial = target.with_extension("partial");
      io::copy(&mut entry, &mut File::create(&partial)?).map_err(damaged)?;
      fs::set_permissions(&partial, Permissions::from_mode(0o755))?;
      fs::rename(&partial, target)?;
      return Ok(());
   }
   Err(Error::Failed("the archive has no ffmpeg".to_owned()))
}

#[cfg(test)]
mod tests {
   use std::{
      fs::{
         self,
         File,
      },
      os::unix::fs::PermissionsExt,
      path::{
         Path,
         PathBuf,
      },
      thread,
      time::{
         Duration,
         Instant,
      },
   };

   use liblzma::write::XzEncoder;

   use super::{
      FFMPEG,
      Running,
      command,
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
         for name in ["doc/ffmpeg", "bin/ffmpeg"] {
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
         extract(&self.dir.join("a.tar.xz"), &self.dir.join(FFMPEG))
      }
   }

   impl Drop for Fixture {
      fn drop(&mut self) {
         let _ = fs::remove_dir_all(&self.dir);
      }
   }

   #[test]
   fn extracts_ffmpeg_executable() {
      let fixture = Fixture::new("extract");
      fixture.extract().expect("ffmpeg");
      let path = fixture.dir.join(FFMPEG);
      assert_eq!(fs::read_to_string(&path).expect("ffmpeg"), "bin/ffmpeg");
      let mode = fs::metadata(&path).expect("a mode").permissions().mode();
      assert_eq!(mode & 0o111, 0o111);
   }

   #[test]
   fn a_cut_archive_installs_nothing() {
      let fixture = Fixture::new("cut");
      let archive = fixture.dir.join("a.tar.xz");
      let content = fs::read(&archive).expect("the archive");
      fs::write(&archive, &content[..content.len() / 2]).expect("half of it");
      assert!(fixture.extract().is_err());
      assert!(!fixture.dir.join(FFMPEG).exists());
   }

   #[test]
   fn a_program_steps_back_and_ends_with_its_thread() {
      let started = Instant::now();
      let mut process = thread::spawn(|| {
         let mut sleep = command(Path::new("sleep"));
         let process = Running::start(sleep.arg("30")).expect("a program").process;
         let stat = fs::read_to_string(format!("/proc/{}/stat", process.id())).expect("its state");
         // The 19th field, counted from the name in parentheses, the 2nd.
         let nice = stat
            .rsplit(')')
            .next()
            .and_then(|rest| rest.split_whitespace().nth(16));
         assert_eq!(nice, Some("10"));
         process
      })
      .join()
      .expect("a thread");
      process.wait().expect("its end");
      assert!(started.elapsed() < Duration::from_secs(5));
   }
}
