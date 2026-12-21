//! Discord's two-step attachment upload: ask for a signed address, let the
//! native library put the bytes there, then send a message naming the upload.

use crate::{
   FromJson,
   ToJson,
   native::File,
   sunbird::plugin::discord_write::{
      Write,
      WriteMethod,
      send,
   },
};

/// The client-side id tying the upload to the message's attachment.
const ATTACHMENT_ID: &str = "0";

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

/// Asks Discord where to upload `file` for `channel`.
pub async fn request_slot(channel: u64, file: &File) -> Result<Slot, String> {
   let body = SlotRequest {
      files: &[Wanted {
         id:        ATTACHMENT_ID,
         filename:  &file.name,
         file_size: file.size,
      }],
   }
   .to_json();
   let reply = post(format!("/channels/{channel}/attachments"), body).await?;
   Slots::parse(&reply)
      .and_then(|slots| slots.attachments.into_iter().next())
      .ok_or_else(|| "Discord gave no upload address".to_owned())
}

/// Sends `content` to `channel` with the file uploaded to `slot`.
pub async fn send_message(
   channel: u64,
   content: &str,
   file: &File,
   slot: &Slot,
) -> Result<(), String> {
   let body = Message {
      content,
      attachments: &[Attached {
         id:                ATTACHMENT_ID,
         filename:          &file.name,
         uploaded_filename: &slot.upload_filename,
      }],
   }
   .to_json();
   post(format!("/channels/{channel}/messages"), body)
      .await
      .map(drop)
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
