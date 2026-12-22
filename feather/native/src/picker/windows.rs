use std::{
   ffi::OsString,
   os::windows::ffi::OsStringExt,
   path::PathBuf,
   ptr,
};

use windows_sys::Win32::UI::{
   Controls::Dialogs::{
      CommDlgExtendedError,
      GetOpenFileNameW,
      OFN_DONTADDTORECENT,
      OFN_EXPLORER,
      OFN_FILEMUSTEXIST,
      OFN_NOCHANGEDIR,
      OFN_PATHMUSTEXIST,
      OPENFILENAMEW,
   },
   WindowsAndMessaging::GetForegroundWindow,
};

use crate::{
   error::{
      Error,
      Result,
   },
   wide,
};

/// The window in front, which is Discord's while the user runs a command.
pub fn owner() -> usize {
   // SAFETY: takes no arguments and only reads which window is in front.
   unsafe { GetForegroundWindow() }.addr()
}

/// Asks for any file, None when the user cancels. `owner` is the window to
/// open over (0 for none), so the picker never hides behind Discord. Runs on a
/// job thread, never Discord's UI thread, since the picker pumps window
/// messages.
pub fn pick(owner: usize) -> Result<Option<PathBuf>> {
   let mut file = vec![0u16; 32_768];
   let title = wide("Choose a file to compress");
   let filter = wide("All files\0*.*\0");
   let mut ofn = OPENFILENAMEW {
      lStructSize: u32::try_from(size_of::<OPENFILENAMEW>()).unwrap_or(u32::MAX),
      hwndOwner: ptr::without_provenance_mut(owner),
      lpstrFilter: filter.as_ptr(),
      nFilterIndex: 1,
      lpstrFile: file.as_mut_ptr(),
      nMaxFile: u32::try_from(file.len()).unwrap_or(u32::MAX),
      lpstrTitle: title.as_ptr(),
      Flags: OFN_PATHMUSTEXIST
         | OFN_FILEMUSTEXIST
         | OFN_NOCHANGEDIR
         | OFN_EXPLORER
         | OFN_DONTADDTORECENT,
      ..OPENFILENAMEW::default()
   };
   // SAFETY: every pointer in `ofn` points into a buffer that outlives this
   // modal call, and `file` holds `nMaxFile` writable units.
   if unsafe { GetOpenFileNameW(&raw mut ofn) } == 0 {
      // SAFETY: reads this thread's last dialog error, with no arguments.
      return match unsafe { CommDlgExtendedError() } {
         0 => Ok(None),
         code => {
            Err(Error::Failed(format!(
               "the file picker failed (error {code:#x})"
            )))
         },
      };
   }
   let end = file
      .iter()
      .position(|&unit| unit == 0)
      .unwrap_or(file.len());
   Ok(Some(OsString::from_wide(&file[..end]).into()))
}
