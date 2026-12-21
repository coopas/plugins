use std::{
   fmt,
   io,
};

#[derive(Debug)]
pub enum Error {
   /// The user closed the picker or pressed Cancel.
   Cancelled,
   /// Even the smallest attempt came out over the limit.
   TooLarge,
   Io(io::Error),
   /// A download, an upload or ffmpeg failed, and why.
   Failed(String),
}

impl fmt::Display for Error {
   fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
      match self {
         Self::Cancelled => f.write_str("cancelled"),
         Self::TooLarge => f.write_str("it can't get under the limit"),
         Self::Io(err) => err.fmt(f),
         Self::Failed(why) => f.write_str(why),
      }
   }
}

impl From<zip::result::ZipError> for Error {
   fn from(err: zip::result::ZipError) -> Self {
      Self::Failed(format!("zipping failed: {err}"))
   }
}

impl From<io::Error> for Error {
   fn from(err: io::Error) -> Self {
      Self::Io(err)
   }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
