//! `/compress`: picks a file of any size, shrinks it under the upload limit of
//! the channel it goes to, and sends it there.
//!
//! Command attachments stop at 25 MiB and the plugin can't run ffmpeg, so a
//! native library (`native/`) picks, compresses and uploads the file on its own
//! threads. This half finds the limit, talks to Discord, and shows progress.

mod dialog;
mod limit;
mod native;
mod upload;

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   commands::{
      Argument,
      Command,
      Outcome,
      Parameter,
      ParameterKind,
      Value,
      declare,
   },
   host::{
      defer,
      sleep,
   },
   log::{
      Level,
      write,
   },
   types::Place,
   ui::{
      Progress,
      toast,
   },
};

use crate::{
   dialog::ProgressDialog,
   native::{
      File,
      Library,
      Phase,
      Reason,
      Status,
   },
};

/// How often the native library is asked how far it got.
const POLL_MS: u32 = 250;

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Hook {
   Compress,
   Dialog,
   Cancel,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "limitOverride",
      title = "Upload limit override (MiB)",
      description = "0 works it out from your Nitro and the server's boosts",
      default = 0.0
   )]
   limit_override: f64,
}

/// Where a `/compress` sends its file, and the text going with it.
struct Request {
   channel: u64,
   guild:   Option<u64>,
   message: String,
}

#[derive(Default)]
struct State {
   library:   Option<Library>,
   command:   Option<Command>,
   /// The `/compress` waiting for its deferred run, which takes it.
   pending:   Option<Request>,
   running:   bool,
   cancelled: bool,
   dialog:    Option<ProgressDialog>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

enum Failure {
   Cancelled,
   TooLarge,
   Error(String),
}

impl From<String> for Failure {
   fn from(why: String) -> Self {
      Self::Error(why)
   }
}

impl From<&str> for Failure {
   fn from(why: &str) -> Self {
      Self::Error(why.to_owned())
   }
}

fn cancelled() -> bool {
   STATE.with_borrow(|state| state.cancelled)
}

const fn busy(phase: Phase) -> bool {
   matches!(
      phase,
      Phase::Picking | Phase::Preparing | Phase::Compressing | Phase::Uploading
   )
}

/// Polls the library until `done` accepts its phase, updating the dialog on
/// the way and passing a cancel on to it.
async fn wait(library: Library, done: impl Fn(Phase) -> bool) -> Result<Status, Failure> {
   loop {
      let status = library.status()?;
      match status.phase {
         Phase::Failed if status.reason == Some(Reason::TooLarge) => return Err(Failure::TooLarge),
         Phase::Failed => return Err(status.detail.unwrap_or_default().into()),
         Phase::Cancelled => return Err(Failure::Cancelled),
         Phase::Idle => return Err("the native library lost track of the file".into()),
         _ => {},
      }
      if cancelled() {
         if !busy(status.phase) {
            return Err(Failure::Cancelled);
         }
         library.cancel();
      } else if done(status.phase) {
         return Ok(status);
      } else {
         let progress = progress(&status);
         STATE.with_borrow(|state| {
            if let Some(dialog) = &state.dialog {
               dialog.update(&progress);
            }
         });
      }
      sleep(POLL_MS).await;
   }
}

fn progress(status: &Status) -> Progress {
   let label = match status.phase {
      Phase::Preparing => "Downloading ffmpeg (first time only)",
      Phase::Ready | Phase::Uploading => "Uploading",
      _ => "Compressing",
   };
   #[expect(
      clippy::cast_possible_truncation,
      reason = "a fraction for a progress bar"
   )]
   let value = status.progress.clamp(0.0, 1.0) as f32;
   Progress {
      value,
      label: format!("{label} {:.0}%", value * 100.0),
   }
}

fn check_cancelled() -> Result<(), Failure> {
   if cancelled() {
      return Err(Failure::Cancelled);
   }
   Ok(())
}

/// Picks, shrinks and sends one file for `request`.
async fn run(library: Library, request: &Request) -> Result<File, Failure> {
   let limits = limit::limits(request.guild, Options::load().limit_override).await;
   // Checked first, since Discord would only refuse it after the whole job.
   if request.message.chars().count() > limits.characters {
      return Err(Failure::Error(format!(
         "the message is longer than {} characters",
         limits.characters
      )));
   }
   library.compress(limits.upload)?;
   let picked = wait(library, |phase| phase != Phase::Picking).await?;
   match ProgressDialog::open("feather", &progress(&picked)) {
      Ok(dialog) => STATE.with_borrow_mut(|state| state.dialog = Some(dialog)),
      // Discord builds without the dialog still get the file sent.
      Err(err) => write(Level::Warn, &format!("no progress dialog: {}", err.name())),
   }
   let file = wait(library, |phase| phase == Phase::Ready)
      .await?
      .file
      .ok_or("the native library named no file")?;
   let slot = upload::request_slot(request.channel, &file).await?;
   check_cancelled()?;
   library.upload(&slot.upload_url)?;
   wait(library, |phase| phase == Phase::Uploaded).await?;
   check_cancelled()?;
   upload::send_message(request.channel, &request.message, &file, &slot).await?;
   Ok(file)
}

fn megabytes(bytes: u64) -> String {
   #[expect(clippy::cast_precision_loss, reason = "shown to one decimal")]
   let mib = bytes as f64 / f64::from(1u32 << 20);
   format!("{mib:.1} MiB")
}

fn text(arguments: Vec<Argument>) -> String {
   arguments
      .into_iter()
      .find_map(|argument| {
         match argument.value {
            Value::Text(text) => Some(text),
            _ => None,
         }
      })
      .unwrap_or_default()
}

struct Feather;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [discord_write, native],
   description: "Adds /compress, which shrinks a picture, video or file to fit your upload limit and sends it",
   version: "0.2.0",
   author: "coopas",
   platform: ["windows-x86_64", "linux-x86_64"],
   warning: "Downloads and runs native code inside Discord to pick, compress and upload files. The first picture, video or audio file also downloads ffmpeg (60 to 120 MB).",
)]
impl Plugin for Feather {
   async fn init() -> Result<(), String> {
      let library = Library::load().await?;
      let command = declare(
         Hook::Compress.into(),
         "compress",
         "Shrinks a picture, video or file to fit your upload limit and sends it here",
         None,
         &[Parameter {
            name:        "message".to_owned(),
            description: "Text to send with the file".to_owned(),
            kind:        ParameterKind::Text,
            required:    false,
         }],
      )
      .map_err(|err| format!("/compress: {err:?}"))?;
      STATE.with_borrow_mut(|state| {
         state.library = Some(library);
         state.command = Some(command);
      });
      Ok(())
   }

   async fn command_with(_tag: Hook, arguments: Vec<Argument>, place: Place) -> Outcome {
      let Some(channel) = place.channel else {
         return Outcome::Reply("Open the channel to send the file to first.".to_owned());
      };
      let started = STATE.with_borrow_mut(|state| {
         if state.running {
            return false;
         }
         state.running = true;
         state.cancelled = false;
         state.pending = Some(Request {
            channel,
            guild: place.guild,
            message: text(arguments),
         });
         true
      });
      if !started {
         return Outcome::Reply("feather is already working on a file.".to_owned());
      }
      // The job can take minutes, which a command shouldn't hold Discord for.
      defer(Hook::Compress.into(), channel);
      Outcome::None
   }

   async fn deferred(_tag: Hook, _id: u64) {
      let (library, request) = STATE.with_borrow_mut(|state| (state.library, state.pending.take()));
      let (Some(library), Some(request)) = (library, request) else {
         return;
      };
      let result = run(library, &request).await;
      if result.is_err() {
         // Stops whatever the library still runs for a job the plugin gave up
         // on.
         library.cancel();
      }
      library.reset();
      STATE.with_borrow_mut(|state| {
         state.dialog = None;
         state.running = false;
      });
      match result {
         Ok(file) if file.compressed => {
            toast(&format!("Sent {} ({})", file.name, megabytes(file.size)));
         },
         Ok(_) | Err(Failure::Cancelled) => {},
         Err(Failure::TooLarge) => toast("feather couldn't get that file under your upload limit"),
         Err(Failure::Error(why)) => {
            write(Level::Warn, &why);
            toast(&format!("feather couldn't send the file: {why}"));
         },
      }
   }

   async fn ui_event(tag: Hook, event: Event, _place: Place) {
      let stop = matches!(
         (tag, event),
         (Hook::Cancel, Event::Press) | (Hook::Dialog, Event::Dismissed)
      );
      if stop {
         STATE.with_borrow_mut(|state| {
            state.cancelled = true;
            state.dialog = None;
         });
      }
   }
}
