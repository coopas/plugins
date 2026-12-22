#[path = "portal.rs"] mod portal;

use std::{
   env,
   ffi::OsString,
   io::Read,
   os::unix::ffi::OsStringExt,
   path::PathBuf,
   process::{
      Child,
      Command,
      Stdio,
   },
   thread,
   time::Duration,
};

use crate::{
   error::{
      Error,
      Result,
   },
   job,
};

const TITLE: &str = "Choose a file to compress";
/// How often an open dialog is checked on.
const POLL: Duration = Duration::from_millis(100);

/// The dialogs run as programs of their own and can't be tied to Discord's
/// window.
pub const fn owner() -> usize {
   0
}

/// Asks for any file, None when the user cancels, with the same dialogs
/// Sunbird opens on Linux, or else the way Discord does.
pub fn pick(_owner: usize) -> Result<Option<PathBuf>> {
   let mut zenity = Command::new("zenity");
   zenity.args(["--file-selection", &format!("--title={TITLE}")]);
   let mut kdialog = Command::new("kdialog");
   kdialog
      .args(["--title", TITLE, "--getopenfilename"])
      .arg(env::var_os("HOME").unwrap_or_else(|| "/".into()));
   run(vec![zenity, kdialog], &portal::pick, &job::cancelled)
}

type Cancelled<'a> = &'a dyn Fn() -> Result<()>;

/// Asks with the first of `dialogs` that works, closing it once `cancelled`
/// fails, or with `portal` when none does.
fn run(
   dialogs: Vec<Command>,
   portal: &dyn Fn(Cancelled<'_>) -> Result<Option<PathBuf>>,
   cancelled: Cancelled<'_>,
) -> Result<Option<PathBuf>> {
   for mut dialog in dialogs {
      dialog
         .stdin(Stdio::null())
         .stdout(Stdio::piped())
         .stderr(Stdio::null());
      match dialog.spawn() {
         Ok(child) => {
            match wait(child, cancelled) {
               // It is installed but doesn't run here.
               Err(Error::Failed(_)) => {},
               answer => return answer,
            }
         },
         // Not installed, or not runnable.
         Err(_) => {},
      }
   }
   portal(cancelled).map_err(|err| {
      match err {
         Error::Cancelled => err,
         _ => {
            Error::Failed(format!(
               "no file picker works, install zenity or kdialog ({err})"
            ))
         },
      }
   })
}

fn wait(mut dialog: Child, cancelled: Cancelled<'_>) -> Result<Option<PathBuf>> {
   let status = loop {
      if let Err(why) = cancelled() {
         // It may have just closed on its own, which is just as good.
         let _ = dialog.kill();
         dialog.wait()?;
         return Err(why);
      }
      if let Some(status) = dialog.try_wait()? {
         break status;
      }
      thread::sleep(POLL);
   };
   let mut stdout = Vec::new();
   if let Some(mut pipe) = dialog.stdout.take() {
      pipe.read_to_end(&mut stdout)?;
   }
   answer(status.success(), status.code(), stdout)
}

/// What a closed dialog says: the path and a newline, which a file's own name
/// may end with too, or exit code 1 for a cancel.
fn answer(success: bool, code: Option<i32>, mut stdout: Vec<u8>) -> Result<Option<PathBuf>> {
   if !success {
      return match code {
         Some(1) => Ok(None),
         _ => {
            Err(Error::Failed(format!(
               "the file picker failed (exit code {code:?})"
            )))
         },
      };
   }
   if stdout.last() == Some(&b'\n') {
      stdout.pop();
   }
   Ok((!stdout.is_empty()).then(|| OsString::from_vec(stdout).into()))
}

#[cfg(test)]
mod tests {
   use std::{
      os::unix::ffi::OsStrExt,
      path::PathBuf,
      process::Command,
      time::{
         Duration,
         Instant,
      },
   };

   use super::{
      Cancelled,
      answer,
      run,
   };
   use crate::error::{
      Error,
      Result,
   };

   fn no_portal(_: Cancelled<'_>) -> Result<Option<PathBuf>> {
      Err(Error::Failed("no bus".to_owned()))
   }

   fn command(line: &[&str]) -> Command {
      let mut command = Command::new(line[0]);
      command.args(&line[1..]);
      command
   }

   #[test]
   fn reads_paths_as_the_bytes_they_are() {
      let path = |stdout: &[u8]| {
         answer(true, Some(0), stdout.to_vec())
            .expect("an answer")
            .expect("a path")
      };
      assert_eq!(
         path("/h/meu vídeo.mp4\n".as_bytes()).to_str(),
         Some("/h/meu vídeo.mp4")
      );
      // Only the dialog's own newline goes.
      assert_eq!(path(b"/h/a\n\n").to_str(), Some("/h/a\n"));
      assert_eq!(
         path(b"/h/\xFF.bin\n").as_os_str().as_bytes(),
         b"/h/\xFF.bin"
      );
   }

   #[test]
   fn tells_a_cancel_from_a_failure() {
      assert!(matches!(answer(false, Some(1), vec![]), Ok(None)));
      assert!(answer(false, Some(127), vec![]).is_err());
      assert!(answer(false, None, vec![]).is_err());
   }

   #[test]
   fn a_missing_dialog_falls_through_to_the_next() {
      let dialogs = vec![command(&["/nonexistent"]), command(&["echo", "/h/a"])];
      let picked = run(dialogs, &no_portal, &|| Ok(())).expect("an answer");
      assert_eq!(picked, Some("/h/a".into()));
   }

   #[test]
   fn a_broken_dialog_falls_through_to_the_next() {
      let dialogs = vec![
         command(&["sh", "-c", "exit 127"]),
         command(&["echo", "/h/a"]),
      ];
      let picked = run(dialogs, &no_portal, &|| Ok(())).expect("an answer");
      assert_eq!(picked, Some("/h/a".into()));
   }

   #[test]
   fn without_a_dialog_the_portal_asks() {
      let portal = |_: Cancelled<'_>| Ok(Some("/h/a".into()));
      let picked = run(vec![command(&["/nonexistent"])], &portal, &|| Ok(()));
      assert_eq!(picked.expect("an answer"), Some("/h/a".into()));
   }

   #[test]
   fn a_cancel_is_final() {
      let portal = |_: Cancelled<'_>| -> Result<Option<PathBuf>> { panic!("asked twice") };
      let picked = run(vec![command(&["sh", "-c", "exit 1"])], &portal, &|| Ok(()));
      assert!(matches!(picked, Ok(None)));
   }

   #[test]
   fn no_dialog_at_all_names_what_to_install() {
      let why = run(vec![command(&["/nonexistent"])], &no_portal, &|| Ok(()))
         .expect_err("no dialog")
         .to_string();
      assert!(why.contains("zenity") && why.contains("kdialog"), "{why}");
   }

   #[test]
   fn cancelling_closes_the_dialog() {
      let started = Instant::now();
      let result = run(vec![command(&["sleep", "30"])], &no_portal, &|| {
         Err(Error::Cancelled)
      });
      assert!(matches!(result, Err(Error::Cancelled)));
      assert!(started.elapsed() < Duration::from_secs(2));
   }
}
