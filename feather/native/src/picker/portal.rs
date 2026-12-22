//! The desktop portal's "open file" window, which Discord itself uses to
//! attach files, for systems with neither zenity nor kdialog.

use std::{
   collections::HashMap,
   ffi::OsString,
   future::poll_fn,
   os::unix::ffi::OsStringExt,
   path::PathBuf,
   pin::Pin,
   sync::mpsc::{
      self,
      RecvTimeoutError,
   },
   task::Poll,
   thread,
   time::Duration,
};

use percent_encoding::percent_decode_str;
use zbus::{
   Connection,
   MessageStream,
   OwnedObjectPath,
   connection,
   export::futures_core::Stream,
   message::Type,
   zvariant::{
      OwnedVariant,
      Variant,
   },
};

use super::{
   POLL,
   TITLE,
};
use crate::error::{
   Error,
   Result,
};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
/// How long the portal may take to start and open its window.
const START: Duration = Duration::from_secs(30);

/// Asks for any file, None when the user cancels. Fails when there is no
/// portal, or once `cancelled` does, though the window then stays until the
/// user closes it.
pub fn pick(cancelled: &dyn Fn() -> Result<()>) -> Result<Option<PathBuf>> {
   let (done, answer) = mpsc::channel();
   thread::Builder::new()
      .name("feather-portal".to_owned())
      .spawn(move || {
         let _ = done.send(zbus::block_on(async {
            let bus = connection::Builder::session()
               .method_timeout(START)
               .build()
               .await?;
            ask(&bus).await
         }));
      })?;
   loop {
      match answer.recv_timeout(POLL) {
         Ok(answer) => return answer.map_err(|err| failed(&err.to_string())),
         Err(RecvTimeoutError::Timeout) => cancelled()?,
         Err(RecvTimeoutError::Disconnected) => return Err(failed("it panicked")),
      }
   }
}

async fn ask(bus: &Connection) -> zbus::Result<Option<PathBuf>> {
   // Listening before asking, so an answer can't come too early. The portal
   // only answers who asked, and this connection asks once.
   let rule = zbus::MatchRule::builder()
      .msg_type(Type::Signal)
      .interface("org.freedesktop.portal.Request")
      .member("Response")
      .build()?;
   let mut answers = MessageStream::for_match_rule(rule, bus, None).await?;
   let options = HashMap::<&str, Variant<'_>>::new();
   let _: OwnedObjectPath = bus
      .call_method(
         Some(PORTAL),
         "/org/freedesktop/portal/desktop",
         Some("org.freedesktop.portal.FileChooser"),
         "OpenFile",
         &("", TITLE, options),
      )
      .await?
      .body()
      .deserialize()?;
   // A portal that goes away never answers. Only from here on, since it may
   // have started just for this.
   let rule = zbus::MatchRule::builder()
      .msg_type(Type::Signal)
      .interface("org.freedesktop.DBus")
      .member("NameOwnerChanged")
      .add_arg(PORTAL)
      .build()?;
   let mut departures = MessageStream::for_match_rule(rule, bus, None).await?;
   let answer = poll_fn(|cx| {
      let answer = Pin::new(&mut answers).poll_next(cx);
      if answer.is_pending() && Pin::new(&mut departures).poll_next(cx).is_ready() {
         return Poll::Ready(None);
      }
      answer
   })
   .await
   .ok_or_else(|| zbus::Error::Failure("the portal went away".to_owned()))??;
   let (code, mut results): (u32, HashMap<String, OwnedVariant>) = answer.body().deserialize()?;
   match code {
      0 => {},
      1 => return Ok(None),
      _ => return Err(zbus::Error::Failure("its window was closed".to_owned())),
   }
   let uris: Vec<String> = results
      .remove("uris")
      .map(Vec::try_from)
      .transpose()?
      .unwrap_or_default();
   uris
      .first()
      .and_then(|uri| path(uri))
      .map(Some)
      .ok_or_else(|| zbus::Error::Failure("it named no file on this computer".to_owned()))
}

/// The path in a `file://` address.
fn path(uri: &str) -> Option<PathBuf> {
   let rest = uri.strip_prefix("file://")?;
   let path = &rest[rest.find('/')?..];
   Some(OsString::from_vec(percent_decode_str(path).collect()).into())
}

fn failed(why: &str) -> Error {
   Error::Failed(format!("the desktop portal failed: {why}"))
}

#[cfg(test)]
mod tests {
   use std::{
      collections::HashMap,
      os::unix::net::UnixStream,
      path::{
         Path,
         PathBuf,
      },
      thread,
      time::Duration,
   };

   use zbus::{
      Connection,
      Guid,
      OwnedObjectPath,
      connection::Builder,
      interface,
      zvariant::{
         OwnedVariant,
         Variant,
      },
   };

   use super::{
      PORTAL,
      ask,
      path,
   };

   const GONE: u32 = u32::MAX;
   const REQUEST: &str = "/org/freedesktop/portal/desktop/request/1_1/t";

   /// A portal whose user has already answered with `code` and `uris`, or that
   /// goes away without an answer when `code` is `GONE`.
   struct Portal {
      code: u32,
      uris: Vec<&'static str>,
   }

   #[interface(name = "org.freedesktop.portal.FileChooser")]
   impl Portal {
      async fn open_file(
         &self,
         _parent: String,
         _title: String,
         _options: HashMap<String, OwnedVariant>,
         #[zbus(connection)] bus: &Connection,
      ) -> OwnedObjectPath {
         let request = OwnedObjectPath::try_from(REQUEST).expect("a path");
         if self.code == GONE {
            let bus = bus.clone();
            thread::spawn(move || {
               thread::sleep(Duration::from_millis(300));
               let _ = zbus::block_on(bus.emit_signal(
                  None::<&str>,
                  "/org/freedesktop/DBus",
                  "org.freedesktop.DBus",
                  "NameOwnerChanged",
                  &(PORTAL, ":1.1", ""),
               ));
            });
            return request;
         }
         let results = HashMap::from([("uris", Variant::from(self.uris.clone()))]);
         bus.emit_signal(
            None::<&str>,
            REQUEST,
            "org.freedesktop.portal.Request",
            "Response",
            &(self.code, results),
         )
         .await
         .expect("an answer sent");
         request
      }
   }

   fn answered(code: u32, uris: Vec<&'static str>) -> zbus::Result<Option<PathBuf>> {
      let (ours, theirs) = UnixStream::pair().expect("a connection");
      let server = thread::spawn(move || {
         zbus::block_on(async {
            let bus = Builder::unix_stream(theirs)
               .server(Guid::generate())
               .p2p()
               .serve_at("/org/freedesktop/portal/desktop", Portal { code, uris })
               .build()
               .await
               .expect("a portal");
            bus.closed().await;
         });
      });
      let answer = zbus::block_on(async {
         let bus = Builder::unix_stream(ours).p2p().build().await?;
         let answer = ask(&bus).await;
         bus.close().await?;
         answer
      });
      server.join().expect("a portal that didn't panic");
      answer
   }

   #[test]
   fn takes_the_file_the_portal_names() {
      let picked = answered(0, vec!["file:///h/meu%20v%C3%ADdeo.mp4"]).expect("an answer");
      assert_eq!(picked.as_deref(), Some(Path::new("/h/meu vídeo.mp4")));
   }

   #[test]
   fn tells_a_cancel_from_a_failure() {
      assert!(matches!(answered(1, vec![]), Ok(None)));
      assert!(answered(2, vec![]).is_err());
      assert!(answered(0, vec![]).is_err());
   }

   #[test]
   fn a_portal_that_goes_away_is_a_failure() {
      assert!(answered(GONE, vec![]).is_err());
   }

   #[test]
   fn reads_only_file_addresses() {
      assert_eq!(path("file:///h/50%25.png"), Some("/h/50%.png".into()));
      assert_eq!(path("file://localhost/h/a"), Some("/h/a".into()));
      assert_eq!(path("https://example.com/a"), None);
   }
}
