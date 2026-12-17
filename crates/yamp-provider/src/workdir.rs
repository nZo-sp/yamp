//! Per-download work folders: every provider downloads into a fresh folder outside the
//! library, and only the finished file is moved into the downloads folder. Work files
//! (partial downloads, post-processing temporaries) never show up in a library scan.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A new empty folder under `root` (created if needed), named after `prefix`.
pub(crate) fn create(root: &Path, prefix: &str) -> std::io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::fs::create_dir_all(root)?;
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = root.join(format!("{prefix}-{}-{n}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// `path` (relative paths are taken from `work_dir`) if it is a file inside `work_dir`.
pub(crate) fn check_inside(work_dir: &Path, path: &Path) -> Result<PathBuf, String> {
    let full = work_dir.join(path);
    let inside = match (full.canonicalize(), work_dir.canonicalize()) {
        (Ok(f), Ok(w)) => f.starts_with(&w) && f != w,
        _ => false,
    };
    if !inside {
        return Err(format!(
            "result path is not inside the work folder: {}",
            path.display()
        ));
    }
    if !full.is_file() {
        return Err(format!("result is not a file: {}", path.display()));
    }
    Ok(full)
}

/// Moves `file` into `dest_dir` under its own name, adding ` (2)`, ` (3)`, ... before the
/// extension if the name is taken. Falls back to copy + remove across file systems.
pub(crate) fn move_unique(file: &Path, dest_dir: &Path) -> std::io::Result<PathBuf> {
    let name = file
        .file_name()
        .ok_or_else(|| std::io::Error::other("no file name"))?;
    let name = Path::new(name);
    let stem = name
        .file_stem()
        .unwrap_or(name.as_os_str())
        .to_string_lossy();
    let ext = name.extension().map(|e| e.to_string_lossy());
    std::fs::create_dir_all(dest_dir)?;
    for n in 1u32.. {
        let candidate = match (n, &ext) {
            (1, _) => name.to_path_buf(),
            (_, Some(ext)) => format!("{stem} ({n}).{ext}").into(),
            (_, None) => format!("{stem} ({n})").into(),
        };
        let target = dest_dir.join(candidate);
        if target.exists() {
            continue;
        }
        if std::fs::rename(file, &target).is_err() {
            // Other file system: copy, refusing to overwrite a file that appeared meanwhile.
            let mut out = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)?;
            let copied =
                std::fs::File::open(file).and_then(|mut f| std::io::copy(&mut f, &mut out));
            if let Err(e) = copied {
                drop(out);
                let _ = std::fs::remove_file(&target);
                return Err(e);
            }
            let _ = std::fs::remove_file(file);
        }
        return Ok(target);
    }
    unreachable!("ran out of suffixes")
}

pub(crate) fn remove(dir: &Path) {
    if let Err(e) = std::fs::remove_dir_all(dir)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(dir = %dir.display(), "cannot remove work folder: {e}");
    }
}

/// Removes the folder when dropped (download finished, failed or cancelled).
pub(crate) struct RemoveOnDrop(pub PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        remove(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_inside_accepts_only_files_in_the_folder() {
        let root = tempfile::tempdir().unwrap();
        let work = create(root.path(), "p").unwrap();
        std::fs::write(work.join("a.m4a"), "x").unwrap();
        std::fs::write(root.path().join("out.m4a"), "x").unwrap();
        std::fs::create_dir(work.join("sub")).unwrap();
        assert_eq!(
            check_inside(&work, Path::new("a.m4a")).unwrap(),
            work.join("a.m4a")
        );
        assert!(check_inside(&work, &work.join("a.m4a")).is_ok());
        assert!(check_inside(&work, Path::new("../out.m4a")).is_err());
        assert!(check_inside(&work, &root.path().join("out.m4a")).is_err());
        assert!(check_inside(&work, Path::new("sub")).is_err());
        assert!(check_inside(&work, Path::new("missing.m4a")).is_err());
        assert!(check_inside(&work, Path::new("")).is_err());
    }

    #[test]
    fn create_makes_distinct_empty_folders() {
        let root = tempfile::tempdir().unwrap();
        let a = create(&root.path().join("work"), "p").unwrap();
        let b = create(&root.path().join("work"), "p").unwrap();
        assert_ne!(a, b);
        assert!(a.is_dir() && b.is_dir());
        drop(RemoveOnDrop(a.clone()));
        assert!(!a.exists());
    }

    #[test]
    fn move_unique_adds_a_suffix_on_conflict() {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("dest");
        for (i, want) in ["A - B.mp3", "A - B (2).mp3", "A - B (3).mp3"]
            .iter()
            .enumerate()
        {
            let src = root.path().join("A - B.mp3");
            std::fs::write(&src, i.to_string()).unwrap();
            assert_eq!(move_unique(&src, &dest).unwrap(), dest.join(want));
            assert!(!src.exists());
        }
        assert_eq!(
            std::fs::read_to_string(dest.join("A - B.mp3")).unwrap(),
            "0"
        );
    }
}
