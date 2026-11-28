// SPDX-License-Identifier: GPL-3.0-or-later
//! Copy dropped files into the shared transfer folder.

use std::io;
use std::path::{Path, PathBuf};

/// Copy each path (file or directory, recursively) into `dir`, never
/// overwriting: name collisions get " (2)", " (3)"… Returns the new paths.
pub fn copy_into(paths: &[PathBuf], dir: &Path) -> io::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let dir_canon = dir.canonicalize()?;
    let mut out = Vec::new();
    for src in paths {
        // Already inside the transfer folder: nothing to copy.
        if src.canonicalize().map(|p| p.parent() == Some(dir_canon.as_path())).unwrap_or(false) {
            out.push(src.clone());
            continue;
        }
        let Some(name) = src.file_name() else { continue };
        let dest = unique(dir, &name.to_string_lossy());
        copy_any(src, &dest)?;
        out.push(dest);
    }
    Ok(out)
}

fn copy_any(src: &Path, dest: &Path) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(src)?;
    if meta.is_dir() {
        std::fs::create_dir_all(dest)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            copy_any(&entry.path(), &dest.join(entry.file_name()))?;
        }
        Ok(())
    } else if meta.file_type().is_symlink() {
        // Follow links to files; skip dangling ones.
        match std::fs::metadata(src) {
            Ok(m) if m.is_file() => std::fs::copy(src, dest).map(|_| ()),
            Ok(m) if m.is_dir() => copy_any(&std::fs::canonicalize(src)?, dest),
            _ => Ok(()),
        }
    } else {
        std::fs::copy(src, dest).map(|_| ())
    }
}

fn unique(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_without_overwrite() {
        let base = std::env::temp_dir().join(format!("capivardp-test-{}", std::process::id()));
        let src = base.join("src");
        let dst = base.join("dst");
        std::fs::create_dir_all(src.join("pasta")).unwrap();
        std::fs::write(src.join("a.txt"), "1").unwrap();
        std::fs::write(src.join("pasta/b.txt"), "2").unwrap();
        let r1 = copy_into(&[src.join("a.txt"), src.join("pasta")], &dst).unwrap();
        let r2 = copy_into(&[src.join("a.txt")], &dst).unwrap();
        assert_eq!(r1[0], dst.join("a.txt"));
        assert!(dst.join("pasta/b.txt").exists());
        assert_eq!(r2[0], dst.join("a (2).txt"));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
