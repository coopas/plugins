//! What the user sees of a job: a panel above their name that leaves Discord
//! usable, and a dialog to confirm. Discord builds without the panel get a
//! dialog instead, which can be closed without stopping the job.

use crate::{
   Hook,
   sunbird::plugin::ui::{
      Align,
      Button,
      ButtonStyle,
      Component,
      Dialog,
      DialogSize,
      Icon,
      Mounted,
      Node,
      Panel,
      PanelButton,
      PanelProgress,
      Progress,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      UserPanel,
      add_user_panel,
      mount,
      open_dialog,
   },
};

/// Two arrows pushing toward a line between them.
const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 2v6M8.5 5.5 12 9l3.5-3.5M4 12h16M12 22v-6M8.5 18.5 12 15l3.5 3.5" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

/// One moment of a job.
#[derive(Clone)]
pub struct Step {
   pub title:    String,
   pub subtitle: String,
   /// How far it is, from 0 to 1.
   pub value:    f32,
   /// Under the bar's right end.
   pub left:     String,
}

/// Whether to send a file.
#[derive(Clone)]
pub struct Question {
   /// The file's name, short enough to show.
   pub name:  String,
   /// What became of it.
   pub lines: Vec<String>,
   /// How many files it is sent as.
   pub parts: usize,
}

impl Question {
   fn title(&self) -> String {
      match self.parts {
         1 => format!("Send {}?", self.name),
         parts => format!("Send {} in {parts} parts?", self.name),
      }
   }

   fn send(&self) -> String {
      match self.parts {
         1 => "Send".to_owned(),
         parts => format!("Send {parts} files"),
      }
   }
}

pub struct JobPanel(UserPanel);

impl JobPanel {
   /// Hidden until a job runs.
   pub fn new() -> Result<Self, UiError> {
      add_user_panel(None).map(Self)
   }

   pub fn show(&self, step: &Step) {
      self.0.update(Some(&Panel {
         image:    None,
         title:    step.title.clone(),
         subtitle: step.subtitle.clone(),
         progress: Some(PanelProgress {
            value: step.value,
            start: percent(step.value),
            end:   step.left.clone(),
         }),
         buttons:  vec![panel_button(Hook::Cancel, "Cancel", false)],
      }));
   }

   /// Asks whether to send, for as long as it takes.
   pub fn ask(&self, question: &Question) {
      self.0.update(Some(&Panel {
         image:    None,
         title:    "Ready to send".to_owned(),
         subtitle: format!("{}\n{}", question.name, question.lines[0]),
         progress: None,
         buttons:  vec![
            panel_button(Hook::Send, &question.send(), true),
            panel_button(Hook::Cancel, "Discard", false),
         ],
      }));
   }

   pub fn hide(&self) {
      self.0.update(None);
   }
}

fn percent(value: f32) -> String {
   format!("{:.0}%", value * 100.0)
}

fn panel_button(tag: Hook, label: &str, active: bool) -> PanelButton {
   PanelButton {
      tag: tag.into(),
      label: label.to_owned(),
      icon: None,
      active,
   }
}

/// The progress where there is no panel. Dropping it closes it.
pub struct ProgressDialog {
   _mounted: Mounted,
   bar:      Node,
}

impl ProgressDialog {
   pub fn open(step: &Step) -> Result<Self, UiError> {
      let root = column()?;
      let bar = Node::create_progress(Hook::Hide.into(), &bar(step))?;
      root.insert(&bar, None);
      let cancel = button(Hook::Cancel, "Cancel", ButtonStyle::Secondary)?;
      let mounted = open_dialog(&small("feather"), &root, Some(&cancel))?;
      Ok(Self {
         _mounted: mounted,
         bar,
      })
   }

   pub fn update(&self, step: &Step) {
      // A closed dialog has nothing to update, and the job goes on regardless.
      let _ = self.bar.update_progress(&bar(step));
   }
}

fn bar(step: &Step) -> Progress {
   Progress {
      value: step.value,
      label: format!("{} {} {}", step.title, percent(step.value), step.left),
   }
}

/// Asks `question`. With `enter` the Enter key sends the file, which is wrong
/// for a dialog that opens over someone typing.
pub fn confirm(question: &Question, enter: bool) -> Result<Mounted, UiError> {
   let root = column()?;
   for line in &question.lines {
      let text = Component::Text(Text {
         value: line.clone(),
         style: TextStyle::Body,
         color: None,
      });
      root.insert(&Node::create(Hook::Hide.into(), &text)?, None);
   }
   let footer = Node::create(
      Hook::Hide.into(),
      &Component::Row(Stack {
         gap:   Space::Sm,
         align: Align::Center,
         wrap:  false,
      }),
   )?;
   let send = if enter {
      ButtonStyle::Primary
   } else {
      ButtonStyle::Secondary
   };
   footer.insert(
      &button(Hook::Cancel, "Discard", ButtonStyle::Secondary)?,
      None,
   );
   footer.insert(&button(Hook::Send, &question.send(), send)?, None);
   open_dialog(&small(&question.title()), &root, Some(&footer))
}

/// The chat bar's button, up until the result is dropped.
pub fn chat_button() -> Result<Mounted, UiError> {
   let node = Node::create(
      Hook::Compress.into(),
      &Component::Button(Button {
         label:    "Compress and send a file".to_owned(),
         icon:     Some(Icon::Svg(ICON.to_owned())),
         style:    ButtonStyle::Icon,
         active:   false,
         disabled: false,
      }),
   )?;
   mount(sunbird_sdk::Slot::ComposerActions.name(), &node)
}

/// The root of a dialog, whose tag hears that it was closed.
fn column() -> Result<Node, UiError> {
   Node::create(
      Hook::Hide.into(),
      &Component::Column(Stack {
         gap:   Space::Sm,
         align: Align::Stretch,
         wrap:  false,
      }),
   )
}

fn button(tag: Hook, label: &str, style: ButtonStyle) -> Result<Node, UiError> {
   Node::create(
      tag.into(),
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active: false,
         disabled: false,
      }),
   )
}

fn small(title: &str) -> Dialog {
   Dialog {
      title:    title.to_owned(),
      subtitle: None,
      size:     DialogSize::Small,
   }
}
