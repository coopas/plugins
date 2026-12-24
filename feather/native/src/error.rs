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
   /// It doesn't fit in as many files as a message takes either.
   TooManyParts,
   /// It plays too long to fit, and how many seconds would.
   TooLong(u32),
   Io(io::Error),
   /// A download, an upload or ffmpeg failed, and why.
   Failed(String),
}

impl fmt::Display for Error {
   fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
      match self {
         Self::Cancelled => f.write_str("cancelled"),
         Self::TooLarge => f.write_str("it can't get under the limit"),
         Self::TooManyParts => {
            f.write_str("it doesn't fit your upload limit, even split into 10 parts")
         },
         Self::TooLong(seconds) => {
            write!(
               f,
               "it is too long for your upload limit, which fits up to {} min {} s",
               seconds / 60,
               seconds % 60
            )
         },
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
