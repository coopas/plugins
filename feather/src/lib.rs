//! `/compress`: picks a file of any size, shrinks it under the upload limit of
//! the channel it goes to, and sends it there.
//!
//! Command attachments stop at 25 MiB and the plugin can't run ffmpeg, so a
//! native library (`native/`) picks, compresses and uploads the file on its own
//! threads. This half finds the limit, talks to Discord, shows progress, and
//! asks before downloading ffmpeg or sending anything.

mod limit;
mod native;
mod text;
mod upload;
mod view;

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   commands::{
      Argument,
      Choice as Pick,
      ChoiceValue,
      Command,
      CommandOption,
      CommandShape,
      OptionKind,
      Outcome,
      Value,
      declare_command,
   },
   host::{
      defer,
      now,
      sleep,
   },
   log::{
      Level,
      write,
   },
   types::Place,
   ui::{
      Choice,
      Mounted,
      choose,
      notify,
      toast,
   },
};

use crate::{
   native::{
      File,
      Library,
      Phase,
      Reason,
      Split,
      Status,
      on_phone,
   },
   view::{
      JobPanel,
      ProgressDialog,
      Question,
      Step,
   },
};

/// How often the native library is asked how far it got.
const POLL_MS: u32 = 250;
/// Someone who waited longer has gone back to chatting, where a dialog would
/// take the keys they are typing.
const ATTENTIVE_MS: u64 = 15_000;

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Hook {
   Compress,
   Send,
   Cancel,
   /// Dialogs, whose closing only hides them.
   Hide,
}

#[derive(Clone, Copy, sunbird_sdk::Choice)]
enum Codec {
   #[choice(value = "h264", label = "H.264 (plays everywhere)")]
   H264,
   #[choice(value = "h265", label = "H.265 (sharper, some devices can't play it)")]
   H265,
   #[choice(
      value = "av1",
      label = "AV1 (for newer graphics cards, some devices can't play it)"
   )]
   Av1,
}

#[derive(Clone, Copy, sunbird_sdk::Choice)]
enum Encoder {
   #[choice(value = "cpu", label = "Processor (best quality)")]
   Cpu,
   #[choice(
      value = "gpu",
      label = "Graphics card, or a phone's video chip (faster)"
   )]
   Gpu,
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
   #[setting(
      key = "chatButton",
      title = "Chat bar button",
      description = "Show a button in the chat bar that does what /compress does",
      default = true
   )]
   chat_button:    bool,
   #[setting(
      key = "codec",
      title = "Video codec",
      description = "What videos are encoded in, unless /compress says otherwise",
      default = Codec::H264
   )]
   codec:          Codec,
   #[setting(
      key = "encoder",
      title = "Video encoder",
      description = "What encodes videos. The processor stands in where the other can't",
      default = Encoder::Cpu
   )]
   encoder:        Encoder,
}

/// Where a `/compress` sends its file, and the text going with it.
struct Request {
   channel: u64,
   guild:   Option<u64>,
   message: String,
   codec:   Codec,
   encoder: Encoder,
}

#[derive(Default)]
struct State {
   library:   Option<Library>,
   command:   Option<Command>,
   button:    Option<Mounted>,
   panel:     Option<JobPanel>,
   /// The `/compress` waiting for its deferred run, which takes it.
   pending:   Option<Request>,
   running:   bool,
   cancelled: bool,
   /// Whether the user said to send the file.
   confirmed: bool,
   /// Shows progress where there is no panel.
   progress:  Option<ProgressDialog>,
   question:  Option<Mounted>,
   /// What the user last saw of the job, to show again.
   shown:     Option<Shown>,
}

#[derive(Clone)]
enum Shown {
   Progress(Step),
   Question(Question),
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
      Phase::Picking | Phase::Opening | Phase::Preparing | Phase::Compressing | Phase::Uploading
   )
}

/// Polls the library until `done` accepts its phase, showing progress on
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
         show(&status);
      }
      sleep(POLL_MS).await;
   }
}

fn show(status: &Status) {
   // The file dialog is in front until then.
   if status.phase == Phase::Picking {
      return;
   }
   let step = step(status);
   STATE.with_borrow_mut(|state| {
      if let Some(panel) = &state.panel {
         panel.show(&step);
      }
      if let Some(dialog) = &state.progress {
         dialog.update(&step);
      }
      state.shown = Some(Shown::Progress(step));
   });
}

fn step(status: &Status) -> Step {
   let parts = status
      .file
      .as_ref()
      .and_then(|file| file.parts.as_ref())
      .map_or(1, Vec::len);
   let title = match status.phase {
      Phase::Opening => "Opening the file".to_owned(),
      Phase::Preparing => "Downloading ffmpeg".to_owned(),
      Phase::Uploading if parts > 1 => format!("Uploading {} of {parts}", status.attempt),
      Phase::Ready | Phase::Uploading | Phase::Uploaded => "Uploading".to_owned(),
      _ if status.attempt > 1 => format!("Still too large, try {}", status.attempt),
      _ => "Compressing".to_owned(),
   };
   #[expect(
      clippy::cast_possible_truncation,
      reason = "a fraction for a progress bar"
   )]
   let value = status.progress.clamp(0.0, 1.0) as f32;
   Step {
      title,
      subtitle: status.name.as_deref().map(text::short).unwrap_or_default(),
      value,
      left: status.seconds_left.map(text::time_left).unwrap_or_default(),
   }
}

/// Asks before ffmpeg is downloaded, saying from where.
async fn allow_ffmpeg(status: &Status) -> bool {
   let Some(download) = &status.download else {
      return false;
   };
   let phone = on_phone();
   let mut message = format!(
      "feather shrinks pictures, videos and audio with ffmpeg, a free program (GPL-3.0) that \
       isn't on this {}. Download it once from {}? It is {} MB, and checked against a fixed \
       SHA-256 before it runs.",
      if phone { "phone" } else { "computer" },
      download.source,
      download.megabytes
   );
   if !phone {
      message.push_str(
         "\n\nIf you'd rather install ffmpeg 9 or newer yourself, feather uses that one.",
      );
   }
   let option = |label: &str| {
      Choice {
         label:  label.to_owned(),
         icon:   None,
         danger: false,
      }
   };
   let picked = choose(Some("Download ffmpeg?".to_owned()), Some(message), vec![
      option("Download"),
      option("Not now"),
   ])
   .await;
   picked == Some(0)
}

/// Shows what became of the file, and waits for the user to send or discard
/// it. `started` is when they picked it.
async fn confirm(file: &File, limit: u64, request: &Request, started: u64) -> Result<(), Failure> {
   let parts = file.uploads().len();
   let lines = if let Some(split) = file.split {
      text::split(file.original, limit, parts, split == Split::Zips)
   } else if file.compressed {
      let sides = file.sides.as_deref().and_then(|sides| {
         match sides {
            [before, after] => Some((*before, *after)),
            _ => None,
         }
      });
      let mut lines = text::result(file.original, file.size, sides, file.rough);
      if let Some(used) = &file.encoder {
         let wanted = (
            request.codec.as_str(),
            matches!(request.encoder, Encoder::Gpu),
         );
         lines.extend(text::encoder(wanted, (&used.codec, used.gpu), on_phone()));
      }
      lines
   } else {
      vec![format!(
         "{}. It already fits, so it is sent unchanged.",
         text::megabytes(file.size)
      )]
   };
   let question = Question {
      name: text::short(&file.name),
      lines,
      parts,
   };
   let attentive = now().saturating_sub(started) < ATTENTIVE_MS;
   let phone = on_phone();
   let (has_panel, watching) = STATE.with_borrow_mut(|state| {
      let watching = state.progress.take().is_some();
      if let Some(panel) = &state.panel {
         panel.ask(&question);
      }
      state.shown = Some(Shown::Question(question.clone()));
      (state.panel.is_some(), watching)
   });
   // A phone's dialog covers the whole chat, so it only opens for someone who
   // still looks at the job.
   if attentive || (!has_panel && (watching || !phone)) {
      match view::confirm(&question, attentive) {
         Ok(dialog) => STATE.with_borrow_mut(|state| state.question = Some(dialog)),
         Err(_) if has_panel => {},
         Err(_) => return Err("this Discord build can't ask before sending".into()),
      }
   } else {
      notify(
         &format!("{} is ready to send", question.name),
         Some(&format!(
            "{}\nSend it {}.",
            question.lines.join("\n"),
            if phone {
               "with /compress or its button in the chat bar"
            } else {
               "from the panel above your name, or with /compress"
            }
         )),
         // Nothing takes a lasting one down once the file is dealt with, and on
         // a phone it covers the top of the chat.
         !phone,
      );
   }
   loop {
      check_cancelled()?;
      if STATE.with_borrow(|state| state.confirmed) {
         break;
      }
      sleep(POLL_MS).await;
   }
   STATE.with_borrow_mut(|state| state.question = None);
   Ok(())
}

/// Shows the running job again, in a dialog: the panel can be out of sight, and
/// another plugin's dialog takes the place of ours. False before it has
/// anything to show.
fn show_again() -> bool {
   let Some(shown) = STATE.with_borrow(|state| state.shown.clone()) else {
      return false;
   };
   match shown {
      Shown::Progress(step) => {
         ProgressDialog::open(&step)
            .map(|dialog| STATE.with_borrow_mut(|state| state.progress = Some(dialog)))
      },
      Shown::Question(question) => {
         view::confirm(&question, true)
            .map(|dialog| STATE.with_borrow_mut(|state| state.question = Some(dialog)))
      },
   }
   .is_ok()
}

/// Takes `request` on unless a file is under way.
fn begin(request: Request) -> bool {
   let channel = request.channel;
   let started = STATE.with_borrow_mut(|state| {
      if state.running {
         return false;
      }
      state.running = true;
      state.cancelled = false;
      state.confirmed = false;
      state.pending = Some(request);
      true
   });
   if started {
      // The job can take minutes, which a command shouldn't hold Discord for.
      defer(Hook::Compress.into(), channel);
   }
   started
}

fn check_cancelled() -> Result<(), Failure> {
   if cancelled() {
      return Err(Failure::Cancelled);
   }
   Ok(())
}

/// Shows `status`, in a dialog where there is no panel.
fn open_progress(status: &Status) {
   show(status);
   if STATE.with_borrow(|state| state.panel.is_some()) {
      return;
   }
   match ProgressDialog::open(&step(status)) {
      Ok(dialog) => STATE.with_borrow_mut(|state| state.progress = Some(dialog)),
      // The file is still sent without it.
      Err(err) => write(Level::Warn, &format!("no progress dialog: {}", err.name())),
   }
}

fn hide() {
   STATE.with_borrow_mut(|state| {
      if let Some(panel) = &state.panel {
         panel.hide();
      }
      state.progress = None;
      state.question = None;
      state.shown = None;
   });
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
   library.compress(
      limits.upload,
      request.codec.as_str(),
      matches!(request.encoder, Encoder::Gpu),
   )?;
   let mut status = wait(library, |phase| phase != Phase::Picking).await?;
   let started = now();
   if matches!(status.phase, Phase::Opening | Phase::Compressing) {
      open_progress(&status);
      status = wait(library, |phase| {
         matches!(phase, Phase::Asking | Phase::Ready)
      })
      .await?;
   }
   if status.phase == Phase::Asking {
      hide();
      if !allow_ffmpeg(&status).await {
         return Err(Failure::Cancelled);
      }
      library.install()?;
      status = library.status()?;
      open_progress(&status);
      status = wait(library, |phase| phase == Phase::Ready).await?;
   }
   let file = status
      .file
      .take()
      .ok_or("the native library named no file")?;
   confirm(&file, limits.upload, request, started).await?;
   status.progress = 0.0;
   open_progress(&status);
   let files = file.uploads();
   let slots = upload::request_slots(request.channel, &files).await?;
   check_cancelled()?;
   let urls = slots
      .iter()
      .map(|slot| slot.upload_url.as_str())
      .collect::<Vec<_>>();
   library.upload(&urls)?;
   wait(library, |phase| phase == Phase::Uploaded).await?;
   check_cancelled()?;
   upload::send_message(request.channel, &request.message, &files, &slots).await?;
   Ok(file)
}

/// The text given for the option `name`.
fn text_of<'a>(arguments: &'a [Argument], name: &str) -> Option<&'a str> {
   arguments.iter().find_map(|argument| {
      match &argument.value {
         Value::Text(text) if argument.name == name => Some(text.as_str()),
         _ => None,
      }
   })
}

/// What `/compress` takes. Phones read options from the words after the
/// command, in order, so there the whole text is the message, and the settings
/// say the rest.
fn options() -> Vec<CommandOption> {
   let mut options = vec![option("message", "Text to send with the file", Vec::new())];
   if !on_phone() {
      options.push(option(
         "codec",
         "What a video is encoded in",
         Codec::choices(),
      ));
      options.push(option(
         "encoder",
         "What encodes a video",
         Encoder::choices(),
      ));
   }
   options
}

/// An optional text option, limited to `choices` when there are any.
fn option(
   name: &str,
   description: &str,
   choices: Vec<sunbird::plugin::settings::Choice>,
) -> CommandOption {
   CommandOption {
      name:          name.to_owned(),
      description:   description.to_owned(),
      kind:          OptionKind::Text,
      required:      false,
      choices:       choices
         .into_iter()
         .map(|choice| {
            Pick {
               name:  choice.label,
               value: ChoiceValue::Text(choice.value),
            }
         })
         .collect(),
      min_value:     None,
      max_value:     None,
      min_length:    None,
      max_length:    None,
      channel_types: Vec::new(),
      autocomplete:  false,
   }
}

fn show_button(wanted: bool) {
   let shown = STATE.with_borrow(|state| state.button.is_some());
   if wanted == shown {
      return;
   }
   let button = if wanted {
      view::chat_button()
         .inspect_err(|err| write(Level::Info, &format!("no chat button: {}", err.name())))
         .ok()
   } else {
      None
   };
   STATE.with_borrow_mut(|state| state.button = button);
}

struct Feather;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [discord_write, native],
   description: "Adds /compress, which shrinks a picture, video or file to fit your upload limit and sends it",
   version: "0.4.0",
   author: "coopas",
   platform: ["windows-x86_64", "linux-x86_64", "android-arm64"],
   warning: "Downloads and runs native code inside Discord to pick, compress and upload files. Pictures, videos and audio need ffmpeg, which it asks to download (26 to 120 MB) unless version 9 or newer is installed.",
)]
impl Plugin for Feather {
   async fn init() -> Result<(), String> {
      let library = Library::load().await?;
      let command = declare_command(
         Hook::Compress.into(),
         "compress",
         "Shrinks a picture, video or file to fit your upload limit and sends it here",
         None,
         &CommandShape::Options(options()),
      )
      .map_err(|err| format!("/compress: {err:?}"))?;
      let panel = JobPanel::new()
         .inspect_err(|err| write(Level::Info, &format!("no panel: {}", err.name())))
         .ok();
      STATE.with_borrow_mut(|state| {
         state.library = Some(library);
         state.command = Some(command);
         state.panel = panel;
      });
      show_button(Options::load().chat_button);
      Ok(())
   }

   async fn command_with(_tag: Hook, arguments: Vec<Argument>, place: Place) -> Outcome {
      let Some(channel) = place.channel else {
         return Outcome::Reply("Open the channel to send the file to first.".to_owned());
      };
      let options = Options::load();
      let started = begin(Request {
         channel,
         guild: place.guild,
         message: text_of(&arguments, "message")
            .unwrap_or_default()
            .to_owned(),
         codec: text_of(&arguments, "codec")
            .and_then(|codec| codec.parse().ok())
            .unwrap_or(options.codec),
         encoder: text_of(&arguments, "encoder")
            .and_then(|encoder| encoder.parse().ok())
            .unwrap_or(options.encoder),
      });
      if !started && !show_again() {
         return Outcome::Reply("feather is already working on a file.".to_owned());
      }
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
      hide();
      STATE.with_borrow_mut(|state| state.running = false);
      match result {
         Ok(file) if file.split.is_some() => {
            toast(&format!(
               "Sent {} in {} files",
               file.name,
               file.uploads().len()
            ));
         },
         Ok(file) if file.compressed => {
            toast(&format!(
               "Sent {} ({})",
               file.name,
               text::megabytes(file.size)
            ));
         },
         Ok(_) | Err(Failure::Cancelled) => {},
         Err(Failure::TooLarge) => toast("feather couldn't get that file under your upload limit"),
         Err(Failure::Error(why)) => {
            write(Level::Warn, &why);
            toast(&format!("feather couldn't send the file: {why}"));
         },
      }
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      show_button(options.chat_button);
   }

   async fn ui_event(tag: Hook, event: Event, place: Place) {
      match (tag, event) {
         (Hook::Compress, Event::Press) => {
            let Some(channel) = place.channel else {
               toast("Open the channel to send the file to first");
               return;
            };
            let options = Options::load();
            let started = begin(Request {
               channel,
               guild: place.guild,
               message: String::new(),
               codec: options.codec,
               encoder: options.encoder,
            });
            if !started && !show_again() {
               toast("feather is already working on a file");
            }
         },
         (Hook::Send, Event::Press) => {
            STATE.with_borrow_mut(|state| state.confirmed = true);
         },
         (Hook::Cancel, Event::Press) => {
            STATE.with_borrow_mut(|state| state.cancelled = true);
         },
         (Hook::Hide, Event::Dismissed) => {
            STATE.with_borrow_mut(|state| {
               // Without a panel the question has nowhere else to be answered.
               if state.question.take().is_some() && state.panel.is_none() && !state.confirmed {
                  state.cancelled = true;
               }
               state.progress = None;
            });
         },
         _ => {},
      }
   }
}
