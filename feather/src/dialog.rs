use crate::{
   Hook,
   sunbird::plugin::ui::{
      Align,
      Button,
      ButtonStyle,
      Component,
      Dialog,
      DialogSize,
      Mounted,
      Node,
      Progress,
      Space,
      Stack,
      UiError,
      open_dialog,
   },
};

/// The dialog a running job shows, with a bar and a Cancel button. Dropping it
/// closes it.
pub struct ProgressDialog {
   _mounted: Mounted,
   bar:      Node,
}

impl ProgressDialog {
   pub fn open(title: &str, progress: &Progress) -> Result<Self, UiError> {
      let column = Component::Column(Stack {
         gap:   Space::Sm,
         align: Align::Stretch,
         wrap:  false,
      });
      let root = Node::create(Hook::Dialog.into(), &column)?;
      let bar = Node::create_progress(Hook::Dialog.into(), progress)?;
      root.insert(&bar, None);
      let cancel = Node::create(
         Hook::Cancel.into(),
         &Component::Button(Button {
            label:    "Cancel".to_owned(),
            icon:     None,
            style:    ButtonStyle::Secondary,
            active:   false,
            disabled: false,
         }),
      )?;
      let mounted = open_dialog(
         &Dialog {
            title:    title.to_owned(),
            subtitle: None,
            size:     DialogSize::Small,
         },
         &root,
         Some(&cancel),
      )?;
      Ok(Self {
         _mounted: mounted,
         bar,
      })
   }

   pub fn update(&self, progress: &Progress) {
      // A closed dialog has nothing to update, and the job goes on regardless.
      let _ = self.bar.update_progress(progress);
   }
}
