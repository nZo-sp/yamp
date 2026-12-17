//! Removing a song file on delete (spec 034): the OS trash first, else a rename to
//! `<name>.yamp-deleted` in the same folder. Never a hard delete.

use std::path::{Path, PathBuf};

/// Suffix of a song file that could not go to the trash. Not an audio extension, so the
/// scanner skips it.
pub const DELETED_SUFFIX: &str = "yamp-deleted";

/// Moves one file to the OS trash.
pub type TrashFn = fn(&Path) -> Result<(), String>;

/// The OS trash: Recycle Bin, freedesktop trash or Finder trash.
pub fn os_trash(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|e| e.to_string())
}

/// How a song file left the library folder.
#[derive(Debug, PartialEq, Eq)]
pub enum Removed {
    Trashed,
    /// Renamed instead: new path relative to the library root, and the trash error.
    Renamed {
        rel_path: String,
        reason: String,
    },
}

/// Trashes `root/rel_path`, or renames it if the trash fails. The file must be inside
/// the library root.
pub fn remove(root: &Path, rel_path: &str, trash: TrashFn) -> Result<Removed, String> {
    let target = inside_root(root, rel_path)?;
    let reason = match trash(&target) {
        Ok(()) => return Ok(Removed::Trashed),
        Err(e) => e,
    };
    match rename_deleted(&target) {
        Ok(new) => {
            let name = new.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            let rel_path = match rel_path.rsplit_once('/') {
                Some((dir, _)) => format!("{dir}/{name}"),
                None => name.to_string(),
            };
            Ok(Removed::Renamed { rel_path, reason })
        }
        Err(e) => Err(format!("trash: {reason}; rename: {e}")),
    }
}

/// Canonical path of `root/rel_path`, rejected unless it is inside `root`.
fn inside_root(root: &Path, rel_path: &str) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(root).map_err(|e| format!("library root: {e}"))?;
    let target =
        std::fs::canonicalize(root.join(rel_path)).map_err(|e| format!("song file: {e}"))?;
    if !target.starts_with(&root) {
        return Err("song path is outside the library".into());
    }
    Ok(target)
}

/// Renames `path` to `<name>.yamp-deleted`, or `<name>.N.yamp-deleted` (N = 1, 2, …) if
/// that exists. Returns the new path.
fn rename_deleted(path: &Path) -> std::io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("no file name"))?
        .to_string_lossy()
        .into_owned();
    for n in 0..1000u32 {
        let new_name = match n {
            0 => format!("{name}.{DELETED_SUFFIX}"),
            n => format!("{name}.{n}.{DELETED_SUFFIX}"),
        };
        let new = path.with_file_name(new_name);
        if std::fs::symlink_metadata(&new).is_ok() {
            continue;
        }
        std::fs::rename(path, &new)?;
        return Ok(new);
    }
    Err(std::io::Error::other("too many .yamp-deleted files"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_trash(_: &Path) -> Result<(), String> {
        Err("no trash here".into())
    }

    fn fake_trash(p: &Path) -> Result<(), String> {
        std::fs::remove_file(p).map_err(|e| e.to_string())
    }

    #[test]
    fn trash_success_is_trashed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.mp3"), b"x").unwrap();
        assert_eq!(
            remove(dir.path(), "a.mp3", fake_trash),
            Ok(Removed::Trashed)
        );
        assert!(!dir.path().join("a.mp3").exists());
    }

    #[test]
    fn trash_failure_renames_with_counter_on_collision() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("a.mp3.yamp-deleted"), b"old").unwrap();
        for (n, want) in [
            (1, "sub/a.mp3.1.yamp-deleted"),
            (2, "sub/a.mp3.2.yamp-deleted"),
        ] {
            std::fs::write(sub.join("a.mp3"), n.to_string()).unwrap();
            let got = remove(dir.path(), "sub/a.mp3", no_trash).unwrap();
            assert_eq!(
                got,
                Removed::Renamed {
                    rel_path: want.into(),
                    reason: "no trash here".into()
                }
            );
            assert_eq!(
                std::fs::read_to_string(dir.path().join(want)).unwrap(),
                n.to_string()
            );
        }
        assert_eq!(
            std::fs::read(sub.join("a.mp3.yamp-deleted")).unwrap(),
            b"old"
        );
        assert!(!sub.join("a.mp3").exists());
    }

    #[test]
    fn first_rename_has_no_counter() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.mp3"), b"x").unwrap();
        let got = remove(dir.path(), "a.mp3", no_trash).unwrap();
        assert!(
            matches!(got, Removed::Renamed { rel_path, .. } if rel_path == "a.mp3.yamp-deleted")
        );
    }

    #[test]
    fn outside_root_is_refused_before_any_file_step() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("music");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(dir.path().join("outside.mp3"), b"x").unwrap();
        let err = remove(&root, "../outside.mp3", fake_trash).unwrap_err();
        assert_eq!(err, "song path is outside the library");
        assert!(dir.path().join("outside.mp3").exists());
    }

    #[cfg(unix)]
    #[test]
    fn rename_failure_reports_both_errors_and_keeps_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("ro");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("a.mp3"), b"x").unwrap();
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o555)).unwrap();
        let got = remove(dir.path(), "ro/a.mp3", no_trash);
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
        if std::fs::read_dir(&sub).unwrap().count() > 1 {
            return; // running as root: permissions are not enforced
        }
        let err = got.unwrap_err();
        assert!(err.starts_with("trash: no trash here; rename: "), "{err}");
        assert!(sub.join("a.mp3").exists());
    }

    #[test]
    fn missing_file_fails() {
        let dir = tempfile::tempdir().unwrap();
        let err = remove(dir.path(), "gone.mp3", fake_trash).unwrap_err();
        assert!(err.starts_with("song file: "), "{err}");
    }
}
