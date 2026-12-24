//! Android's "open file" screen, through a small Java class (`android/`) this
//! library carries. Android hands over an open file and no path, so the file is
//! copied to feather's own folder, where ffmpeg and the rest can use it.

use std::{
   ffi::c_void,
   fs::{
      self,
      File,
   },
   io::{
      Read,
      Write,
   },
   os::fd::{
      FromRawFd,
      OwnedFd,
   },
   path::PathBuf,
   ptr,
   sync::OnceLock,
   thread,
   time::Duration,
};

use jni::{
   JNIEnv,
   JavaVM,
   objects::{
      GlobalRef,
      JClass,
      JObject,
      JString,
      JValue,
   },
   sys::{
      JNI_OK,
      jint,
      jsize,
   },
};
use object::{
   Object,
   ObjectSymbol,
};

use crate::{
   dirs,
   error::{
      Error,
      Result,
   },
   job::{
      self,
      Phase,
   },
};

static DEX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/classes.dex"));
const CLASS: &str = "tools.sunbird.feather.Picker";
const POLL: Duration = Duration::from_millis(100);
const CHUNK: usize = 1 << 20;
/// File systems stop at 255 bytes, and the compressed copy adds to the name.
const LONGEST_NAME: usize = 200;

type GetCreatedVms =
   unsafe extern "system" fn(*mut *mut jni::sys::JavaVM, jsize, *mut jsize) -> jint;

/// Android puts the screen over Discord by itself.
pub const fn owner() -> usize {
   0
}

/// Asks for a file and returns feather's copy of it, or `None` when the user
/// backed out.
pub fn pick(_owner: usize) -> Result<Option<PathBuf>> {
   let vm = vm()?;
   let mut env = vm.attach_current_thread().map_err(|err| failed(&err))?;
   let Some((file, name)) = ask(&mut env)? else {
      return Ok(None);
   };
   job::enter(Phase::Opening);
   let dir = dirs::scratch()?.join("picked");
   fs::create_dir_all(&dir)?;
   let path = dir.join(plain(&name));
   copy(file, &path)?;
   Ok(Some(path))
}

fn ask(env: &mut JNIEnv<'_>) -> Result<Option<(File, String)>> {
   let class = class(env)?;
   env.call_static_method(&class, "open", "()V", &[])
      .map_err(|err| thrown(env, &err))?;
   loop {
      thread::sleep(POLL);
      let answer = poll(env, &class)?;
      let Some(answer) = answer else {
         job::cancelled()?;
         continue;
      };
      if answer.is_empty() {
         return Ok(None);
      }
      if let Some(why) = answer.strip_prefix('!') {
         return Err(Error::Failed(format!(
            "Android couldn't open a file: {why}"
         )));
      }
      let (descriptor, name) = answer
         .split_once('/')
         .and_then(|(descriptor, name)| Some((descriptor.parse().ok()?, name)))
         .ok_or_else(|| Error::Failed("Android named no file".to_owned()))?;
      // SAFETY: the class detached the descriptor for us alone to close.
      let file = unsafe { OwnedFd::from_raw_fd(descriptor) };
      return Ok(Some((file.into(), name.to_owned())));
   }
}

fn poll(env: &mut JNIEnv<'_>, class: &JClass<'_>) -> Result<Option<String>> {
   // A frame of its own, since this thread never returns to Java and would
   // keep every string until it ends.
   env.with_local_frame(4, |env| {
      let answer = env
         .call_static_method(class, "poll", "()Ljava/lang/String;", &[])?
         .l()?;
      if answer.is_null() {
         return Ok(None);
      }
      let answer = JString::from(answer);
      let answer = env.get_string(&answer)?;
      Ok(Some(answer.into()))
   })
   .map_err(|err: jni::errors::Error| thrown(env, &err))
}

/// The Java class, loaded once: Android allows no second copy of it to hear
/// from the first one's screen.
fn class<'env>(env: &mut JNIEnv<'env>) -> Result<JClass<'env>> {
   static LOADED: OnceLock<GlobalRef> = OnceLock::new();
   if LOADED.get().is_none() {
      let class = load(env).map_err(|err| thrown(env, &err))?;
      let _ = LOADED.set(class);
   }
   let class = LOADED
      .get()
      .ok_or_else(|| Error::Failed("the file picker didn't load".to_owned()))?;
   env.new_local_ref(class)
      .map(JClass::from)
      .map_err(|err| failed(&err))
}

fn load(env: &mut JNIEnv<'_>) -> jni::errors::Result<GlobalRef> {
   // SAFETY: the bytes are static, and a dex loader only reads them.
   let dex = unsafe { env.new_direct_byte_buffer(DEX.as_ptr().cast_mut(), DEX.len()) }?;
   let parent = env
      .call_static_method(
         "java/lang/ClassLoader",
         "getSystemClassLoader",
         "()Ljava/lang/ClassLoader;",
         &[],
      )?
      .l()?;
   let loader = env.new_object(
      "dalvik/system/InMemoryDexClassLoader",
      "(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V",
      &[JValue::Object(&dex), JValue::Object(&parent)],
   )?;
   let name = JObject::from(env.new_string(CLASS)?);
   let class = env
      .call_method(
         &loader,
         "loadClass",
         "(Ljava/lang/String;)Ljava/lang/Class;",
         &[JValue::Object(&name)],
      )?
      .l()?;
   env.new_global_ref(class)
}

fn copy(mut from: File, to: &std::path::Path) -> Result<()> {
   // 0 for a file that streams in, whose size nobody knows yet.
   let total = from.metadata()?.len();
   let mut file = File::create(to)?;
   let mut buffer = vec![0u8; CHUNK];
   let mut done = 0;
   loop {
      job::cancelled()?;
      let read = from.read(&mut buffer)?;
      if read == 0 {
         return Ok(());
      }
      file.write_all(&buffer[..read])?;
      done += read as u64;
      if total > 0 {
         #[expect(clippy::cast_precision_loss, reason = "a fraction for a progress bar")]
         job::report(done as f64 / total as f64);
      }
   }
}

/// `name` as one file's name, cut in front of its extension when it is long.
fn plain(name: &str) -> String {
   let name = name
      .chars()
      .map(|letter| {
         if letter == '/' || letter.is_control() {
            '_'
         } else {
            letter
         }
      })
      .collect::<String>();
   if name.trim_matches('.').is_empty() {
      return "file".to_owned();
   }
   if name.len() <= LONGEST_NAME {
      return name;
   }
   let extension = name
      .rfind('.')
      .map(|dot| &name[dot..])
      .filter(|extension| extension.len() <= 16)
      .unwrap_or_default();
   let mut end = LONGEST_NAME - extension.len();
   while !name.is_char_boundary(end) {
      end -= 1;
   }
   format!("{}{extension}", &name[..end])
}

fn vm() -> Result<JavaVM> {
   let find = created_vms()
      .ok_or_else(|| Error::Failed("this Android version hides its Java VM".to_owned()))?;
   let (mut vm, mut count) = (ptr::null_mut(), 0);
   // SAFETY: `find` is JNI's `JNI_GetCreatedJavaVMs`, which writes at most the
   // one pointer it is told there is room for.
   let status = unsafe { find(&raw mut vm, 1, &raw mut count) };
   if status != JNI_OK || count < 1 {
      return Err(Error::Failed("Discord runs no Java VM".to_owned()));
   }
   // SAFETY: the process's one VM, which outlives every thread.
   unsafe { JavaVM::from_raw(vm) }.map_err(|err| failed(&err))
}

/// `JNI_GetCreatedJavaVMs`, from the public library that has it since Android
/// 12, else from the runtime itself.
fn created_vms() -> Option<GetCreatedVms> {
   const NAME: &std::ffi::CStr = c"JNI_GetCreatedJavaVMs";
   // SAFETY: both strings are NUL-terminated.
   let public = unsafe {
      let library = libc::dlopen(c"libnativehelper.so".as_ptr(), libc::RTLD_NOW);
      if library.is_null() {
         ptr::null_mut()
      } else {
         libc::dlsym(library, NAME.as_ptr())
      }
   };
   let found = if public.is_null() {
      in_runtime(NAME.to_bytes())?
   } else {
      public
   };
   // SAFETY: JNI fixes the signature behind this name.
   Some(unsafe { std::mem::transmute::<*mut c_void, GetCreatedVms>(found) })
}

/// The address of `name` in the loaded `libart.so`, worked out from the file,
/// since older versions keep apps from asking the linker for it.
fn in_runtime(name: &[u8]) -> Option<*mut c_void> {
   unsafe extern "C" fn visit(
      info: *mut libc::dl_phdr_info,
      _size: usize,
      found: *mut c_void,
   ) -> libc::c_int {
      // SAFETY: the linker passes a valid record, and `found` is the option
      // below.
      let (info, found) = unsafe { (&*info, &mut *found.cast::<Option<(usize, PathBuf)>>()) };
      if info.dlpi_name.is_null() {
         return 0;
      }
      // SAFETY: the name is NUL-terminated.
      let path = unsafe { std::ffi::CStr::from_ptr(info.dlpi_name) }.to_string_lossy();
      if !path.ends_with("/libart.so") {
         return 0;
      }
      let Ok(base) = usize::try_from(info.dlpi_addr) else {
         return 0;
      };
      *found = Some((base, PathBuf::from(path.as_ref())));
      1
   }

   let mut found = None::<(usize, PathBuf)>;
   // SAFETY: `visit` only touches `found`, which outlives the call.
   unsafe { libc::dl_iterate_phdr(Some(visit), (&raw mut found).cast()) };
   let (base, path) = found?;
   let content = fs::read(path).ok()?;
   let file = object::File::parse(&*content).ok()?;
   let symbol = file
      .dynamic_symbols()
      .find(|symbol| symbol.is_definition() && symbol.name_bytes() == Ok(name))?;
   let address = base + usize::try_from(symbol.address()).ok()?;
   Some(ptr::with_exposed_provenance_mut(address))
}

fn failed(err: &jni::errors::Error) -> Error {
   Error::Failed(format!("Android's Java side failed: {err}"))
}

/// As [`failed`], with what Java threw, which no later call may find pending.
fn thrown(env: &mut JNIEnv<'_>, err: &jni::errors::Error) -> Error {
   let Ok(exception) = env.exception_occurred() else {
      return failed(err);
   };
   let _ = env.exception_clear();
   if exception.is_null() {
      return failed(err);
   }
   let text = env
      .call_method(&exception, "toString", "()Ljava/lang/String;", &[])
      .and_then(|text| text.l())
      .and_then(|text| {
         let text = JString::from(text);
         env.get_string(&text).map(String::from)
      });
   let _ = env.exception_clear();
   text.map_or_else(
      |_| failed(err),
      |text| Error::Failed(format!("Android's Java side failed: {text}")),
   )
}

#[cfg(test)]
mod tests {
   use super::{
      LONGEST_NAME,
      in_runtime,
      plain,
   };

   #[test]
   fn a_name_stays_one_file() {
      assert_eq!(plain("clip.mp4"), "clip.mp4");
      assert_eq!(plain("../a/b\n.mp4"), ".._a_b_.mp4");
      assert_eq!(plain(".."), "file");
      assert_eq!(plain(""), "file");
   }

   #[test]
   fn a_long_name_keeps_its_extension() {
      let name = plain(&format!("{}.mp4", "\u{9577}".repeat(100)));
      assert!(name.len() <= LONGEST_NAME && name.ends_with("\u{9577}.mp4"));
      let odd = plain(&format!("a.{}", "b".repeat(300)));
      assert_eq!(odd.len(), LONGEST_NAME);
   }

   #[test]
   fn finds_no_runtime_outside_an_app() {
      assert!(in_runtime(b"JNI_GetCreatedJavaVMs").is_none());
   }
}
