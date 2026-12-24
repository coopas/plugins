//! Builds the Android file picker, the one part JNI alone can't do, into the
//! dex file the library carries. Needs a JDK and `ANDROID_HOME`, only there.

use std::{
   env,
   fs,
   path::{
      Path,
      PathBuf,
   },
   process::Command,
};

const SOURCE: &str = "android/tools/sunbird/feather/Picker.java";

fn main() {
   println!("cargo::rerun-if-changed=build.rs");
   if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("android") {
      return;
   }
   println!("cargo::rerun-if-changed={SOURCE}");
   println!("cargo::rerun-if-env-changed=ANDROID_HOME");
   println!("cargo::rerun-if-env-changed=JAVA_HOME");
   let sdk = PathBuf::from(env::var_os("ANDROID_HOME").expect("ANDROID_HOME, the Android SDK"));
   let platform = newest(&sdk.join("platforms")).join("android.jar");
   let d8 = newest(&sdk.join("build-tools")).join("lib/d8.jar");
   let out = PathBuf::from(env::var_os("OUT_DIR").expect("set by cargo"));
   let classes = out.join("classes");
   // Classes of an earlier build would end up in the dex file too.
   let _ = fs::remove_dir_all(&classes);
   fs::create_dir_all(&classes).expect("a folder for classes");
   run(
      Command::new(java("javac"))
         .args([
            "-source",
            "11",
            "-target",
            "11",
            "-Xlint:-options",
            "-nowarn",
         ])
         .arg("-classpath")
         .arg(&platform)
         .arg("-d")
         .arg(&classes)
         .arg(SOURCE),
   );
   let compiled = files(&classes);
   run(
      Command::new(java("java"))
         .arg("-cp")
         .arg(d8)
         .args(["com.android.tools.r8.D8", "--release", "--min-api", "26"])
         .arg("--lib")
         .arg(platform)
         .arg("--output")
         .arg(&out)
         .args(compiled),
   );
}

/// The JDK's program `name`, from `JAVA_HOME` when it is set.
fn java(name: &str) -> PathBuf {
   env::var_os("JAVA_HOME").map_or_else(
      || name.into(),
      |home| PathBuf::from(home).join("bin").join(name),
   )
}

/// The folder in `dir` with the highest version in its name.
fn newest(dir: &Path) -> PathBuf {
   let version = |path: &PathBuf| {
      let name = path.file_name().unwrap_or_default().to_string_lossy();
      name
         .split(|letter: char| !letter.is_ascii_digit())
         .filter_map(|part| part.parse::<u32>().ok())
         .collect::<Vec<_>>()
   };
   fs::read_dir(dir)
      .unwrap_or_else(|err| panic!("{}: {err}", dir.display()))
      .flatten()
      .map(|entry| entry.path())
      .max_by_key(version)
      .unwrap_or_else(|| panic!("{} is empty", dir.display()))
}

fn files(dir: &Path) -> Vec<PathBuf> {
   fs::read_dir(dir)
      .expect("a readable folder")
      .flatten()
      .flat_map(|entry| {
         let path = entry.path();
         if path.is_dir() {
            files(&path)
         } else {
            vec![path]
         }
      })
      .collect()
}

fn run(command: &mut Command) {
   let status = command
      .status()
      .unwrap_or_else(|err| panic!("{command:?}: {err}"));
   assert!(status.success(), "{command:?}: {status}");
}
