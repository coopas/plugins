//! Discord's two-step attachment upload: ask for signed addresses, let
//! the native library put the bytes there, then send a message naming the
//! uploads.

use crate::{
   FromJson,
   ToJson,
   native::Part,
   sunbird::plugin::discord_write::{
      Write,
      WriteMethod,
      send,
   },
};

#[derive(sunbird_sdk::ToJson)]
struct SlotRequest<'a> {
   files: &'a [Wanted<'a>],
}

#[derive(sunbird_sdk::ToJson)]
struct Wanted<'a> {
   id:        &'a str,
   filename:  &'a str,
   file_size: u64,
}

#[derive(sunbird_sdk::FromJson)]
struct Slots {
   attachments: Vec<Slot>,
}

/// Where to put the bytes, and the name Discord stores them under.
#[derive(sunbird_sdk::FromJson)]
pub struct Slot {
   pub upload_url:      String,
   pub upload_filename: String,
}

#[derive(sunbird_sdk::ToJson)]
struct Message<'a> {
   content:     &'a str,
   attachments: &'a [Attached<'a>],
}

#[derive(sunbird_sdk::ToJson)]
struct Attached<'a> {
   id:                &'a str,
   filename:          &'a str,
   uploaded_filename: &'a str,
}

/// Asks Discord where to upload each of `files` for `channel`, in their order.
pub async fn request_slots(channel: u64, files: &[Part]) -> Result<Vec<Slot>, String> {
   let ids = ids(files);
   let wanted = files
      .iter()
      .zip(&ids)
      .map(|(file, id)| {
         Wanted {
            id,
            filename: &file.name,
            file_size: file.size,
         }
      })
      .collect::<Vec<_>>();
   let body = SlotRequest { files: &wanted }.to_json();
   let reply = post(format!("/channels/{channel}/attachments"), body).await?;
   Slots::parse(&reply)
      .map(|slots| slots.attachments)
      .filter(|slots| slots.len() == files.len())
      .ok_or_else(|| "Discord gave no upload address".to_owned())
}

/// Sends `content` to `channel` with `files`, each uploaded to the one of
/// `slots` in its place.
pub async fn send_message(
   channel: u64,
   content: &str,
   files: &[Part],
   slots: &[Slot],
) -> Result<(), String> {
   let ids = ids(files);
   let attached = files
      .iter()
      .zip(slots)
      .zip(&ids)
      .map(|((file, slot), id)| {
         Attached {
            id,
            filename: &file.name,
            uploaded_filename: &slot.upload_filename,
         }
      })
      .collect::<Vec<_>>();
   let body = Message {
      content,
      attachments: &attached,
   }
   .to_json();
   post(format!("/channels/{channel}/messages"), body)
      .await
      .map(drop)
}

/// The client-side ids tying each upload to the message's attachment.
fn ids(files: &[Part]) -> Vec<String> {
   (0..files.len()).map(|at| at.to_string()).collect()
}

/// The body of a successful POST of JSON `body` to `path`.
async fn post(path: String, body: String) -> Result<String, String> {
   let response = send(Write {
      method: WriteMethod::Post,
      path,
      body: Some(body),
   })
   .await
   .map_err(|err| format!("couldn't reach Discord ({})", err.name()))?;
   if !(200..300).contains(&response.status) {
      return Err(format!("Discord answered {}", response.status));
   }
   Ok(response.body)
}
