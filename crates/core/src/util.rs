use std::fs;
use std::io;
use std::io::Write;
use std::path::Path;

use anyhow::Context;
use anyhow::Result;

pub fn now_ms() -> i64 {
  std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("clock before epoch").as_millis() as i64
}

pub fn now_iso() -> String {
  chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Atomically replace `path` with a file only its owner can read: write a
/// temp file in the same directory, then rename it over the target.
pub fn atomic_write(path: &Path, contents: &[u8]) -> Result<()> {
  let dir = path.parent().context("path has no parent directory")?;
  fs::create_dir_all(dir)?;
  let tmp = dir.join(format!(".{}.claude-swap-tmp", path.file_name().unwrap_or_default().to_string_lossy()));
  let _ = fs::remove_file(&tmp); // a fresh file, so the owner-only mode applies
  let written = (|| -> io::Result<()> {
    let mut f = create_private(&tmp)?;
    f.write_all(contents)?;
    f.sync_all()
  })();
  if let Err(e) = written {
    let _ = fs::remove_file(&tmp);
    return Err(e).with_context(|| format!("writing {}", tmp.display()));
  }
  if let Err(e) = replace(&tmp, path) {
    let _ = fs::remove_file(&tmp);
    return Err(e).with_context(|| format!("replacing {}", path.display()));
  }
  Ok(())
}

/// Create a new file readable and writable by its owner only.
#[cfg(unix)]
fn create_private(path: &Path) -> io::Result<fs::File> {
  use std::os::unix::fs::OpenOptionsExt;
  fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

/// Create a new file. On Windows it inherits the ACL of its directory, and
/// everything written here lives under the user's own profile folder, which
/// other users can't read.
#[cfg(not(unix))]
fn create_private(path: &Path) -> io::Result<fs::File> {
  fs::OpenOptions::new().write(true).create_new(true).open(path)
}

/// Rename `from` over `to`, replacing it.
#[cfg(not(windows))]
fn replace(from: &Path, to: &Path) -> io::Result<()> {
  fs::rename(from, to)
}

/// Rename `from` over `to`, replacing it. Windows refuses to replace a file
/// another process holds open without delete sharing — antivirus scanners
/// and the search indexer do this for a moment after every write — so a
/// refusal is retried for about a second before giving up.
#[cfg(windows)]
fn replace(from: &Path, to: &Path) -> io::Result<()> {
  let mut attempts = 0;
  loop {
    match fs::rename(from, to) {
      Err(e) if e.kind() == io::ErrorKind::PermissionDenied && attempts < 40 => {
        attempts += 1;
        std::thread::sleep(std::time::Duration::from_millis(25));
      }
      result => return result,
    }
  }
}

/// Restrict a directory to its owner. Nothing to do on Windows, where the
/// directories used live under the user's profile and inherit its ACL.
pub fn restrict_dir(path: &Path) {
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
  }
  #[cfg(not(unix))]
  let _ = path;
}
