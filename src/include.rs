use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, FileTimes, Metadata, OpenOptions};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};

use crate::git;
use crate::reflink::{self, CloneError};
use crate::util::{self, bytes_to_path, human};

pub const LIST_FILE: &str = ".worktreeinclude";

const EXISTS: &str = "destination already exists";
const NO_PARENT: &str = "its parent directory is not in the worktree";
const NESTED: &str = "it holds a nested repository or another worktree";

#[derive(Default)]
pub struct Report {
    copied: u64,
    copied_bytes: u64,
    cloned: u64,
    skipped: Vec<(String, &'static str)>,
}

fn count(n: u64) -> String {
    format!("{n} {}", if n == 1 { "entry" } else { "entries" })
}

impl Report {
    pub fn announce(&self, donor: &Path) {
        if self.copied + self.cloned > 0 {
            eprintln!(
                "sharetree: include: copied {} ({}) and cloned {} from {}",
                count(self.copied),
                human(self.copied_bytes),
                count(self.cloned),
                donor.display()
            );
        }
        for (path, why) in &self.skipped {
            eprintln!("sharetree: include: skipped {path} ({why})");
        }
    }
}

pub fn apply(donor: &Path, dest: &Path, min_size: u64, report: &mut Report) -> Result<()> {
    let list = donor.join(LIST_FILE);
    if !list.is_file() {
        return Ok(());
    }
    let entries = entries(donor, &list)?;
    let donor_canon = util::canon(donor);
    let holes: Vec<PathBuf> = git::list_worktrees(donor)?
        .iter()
        .map(|w| util::canon(&w.path))
        .filter(|p| *p != donor_canon)
        .collect();
    let mut copier = Copier {
        min_size,
        clone: true,
        copied_files: 0,
        copied_bytes: 0,
        dirs: Vec::new(),
    };
    for rel in entries {
        let rel = bytes_to_path(&rel);
        let name = rel.to_string_lossy().into_owned();
        let placed = copier
            .place(&donor.join(&rel), &dest.join(&rel), &holes)
            .with_context(|| format!("placing {name}"))?;
        match placed {
            Placed::Skipped(why) => report.skipped.push((name, why)),
            Placed::Copied => {
                report.copied += 1;
                report.copied_bytes += copier.copied_bytes;
            }
            Placed::Cloned => report.cloned += 1,
        }
    }
    Ok(())
}

pub fn run(args: &[OsString]) -> Result<i32> {
    let (mut from, mut path, mut min_size) = (None, None, crate::add::DEFAULT_MIN_SIZE);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--from") => {
                from = Some(it.next().ok_or_else(|| anyhow!("--from requires a path"))?)
            }
            Some("--min-size") => {
                min_size = it
                    .next()
                    .and_then(|v| v.to_str())
                    .ok_or_else(|| anyhow!("--min-size requires a number"))?
                    .parse()?;
            }
            Some(s) if s.starts_with('-') && s.len() > 1 => bail!("include: unknown option {s}"),
            _ if path.is_none() => path = Some(arg),
            _ => bail!("include: unexpected argument {}", arg.to_string_lossy()),
        }
    }
    let path = path.ok_or_else(|| {
        anyhow!("usage: sharetree include [--from <worktree>] [--min-size <bytes>] <worktree>")
    })?;
    let cwd = std::env::current_dir()?;
    let dest = git::toplevel(&cwd.join(path))
        .ok()
        .filter(|top| util::canon(top) == util::canon(&cwd.join(path)))
        .ok_or_else(|| {
            anyhow!(
                "{} is not the root of a git worktree",
                Path::new(path).display()
            )
        })?;
    let donor = match from {
        Some(f) => git::toplevel(&cwd.join(f))?,
        None => git::toplevel(&cwd)
            .ok()
            .filter(|top| util::canon(top) != util::canon(&dest))
            .map_or_else(
                || {
                    git::list_worktrees(&dest)?
                        .into_iter()
                        .find(|w| w.is_main)
                        .map(|w| w.path)
                        .ok_or_else(|| anyhow!("no donor worktree found; pass --from"))
                },
                Ok,
            )?,
    };
    if util::canon(&donor) == util::canon(&dest) {
        bail!("the donor and the destination are the same worktree");
    }
    if util::canon(&git::common_dir(&donor)?) != util::canon(&git::common_dir(&dest)?) {
        bail!(
            "{} belongs to a different repository than {}",
            dest.display(),
            donor.display()
        );
    }
    let mut report = Report::default();
    let result = apply(&donor, &dest, min_size, &mut report);
    report.announce(&donor);
    result.map(|()| 0)
}

fn entries(donor: &Path, list: &Path) -> Result<Vec<Vec<u8>>> {
    let mut exclude = OsString::from("--exclude-from=");
    exclude.push(list);
    let base = ["ls-files", "-z", "--others", "--ignored"].map(OsStr::new);
    let listed = git::split_z(&git::output(
        donor,
        &[&base[..], &[exclude.as_os_str(), OsStr::new("--directory")]].concat(),
    )?);
    if listed.is_empty() {
        return Ok(Vec::new());
    }
    let ignored: HashSet<Vec<u8>> = git::split_z(&git::output(
        donor,
        &[
            &base[..],
            &[OsStr::new("--exclude-standard"), OsStr::new("--directory")],
        ]
        .concat(),
    )?)
    .into_iter()
    .collect();

    let mut found = Vec::new();
    let mut pending = listed;
    while !pending.is_empty() {
        let mut deeper = Vec::new();
        for item in pending {
            if covered(&ignored, &item) {
                found.push(item);
            } else if item.ends_with(b"/") {
                children(donor, &item, &mut deeper)?;
            }
        }
        pending = deeper;
    }
    found.sort();
    found.dedup();
    let mut out: Vec<Vec<u8>> = Vec::new();
    for item in found {
        if out
            .last()
            .is_some_and(|dir| dir.ends_with(b"/") && item.starts_with(dir))
        {
            continue;
        }
        out.push(item);
    }
    for item in &mut out {
        if item.ends_with(b"/") {
            item.pop();
        }
    }
    Ok(out)
}

fn covered(ignored: &HashSet<Vec<u8>>, item: &[u8]) -> bool {
    ignored.contains(item)
        || item
            .iter()
            .enumerate()
            .any(|(i, &b)| b == b'/' && i + 1 < item.len() && ignored.contains(&item[..=i]))
}

fn children(donor: &Path, dir: &[u8], out: &mut Vec<Vec<u8>>) -> io::Result<()> {
    let path = donor.join(bytes_to_path(dir));
    if path.join(".git").symlink_metadata().is_ok() {
        return Ok(());
    }
    for e in fs::read_dir(&path)? {
        let e = e?;
        let mut child = dir.to_vec();
        child.extend_from_slice(e.file_name().as_bytes());
        if e.file_type()?.is_dir() {
            child.push(b'/');
        }
        out.push(child);
    }
    Ok(())
}

enum Placed {
    Skipped(&'static str),
    Copied,
    Cloned,
}

struct Copier {
    min_size: u64,
    clone: bool,
    copied_files: u64,
    copied_bytes: u64,
    dirs: Vec<(PathBuf, PathBuf, Metadata)>,
}

fn staged(dst: &Path) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(dst.file_name().unwrap_or_default());
    name.push(".sharetree-include");
    dst.with_file_name(name)
}

fn remove_any(p: &Path) -> io::Result<()> {
    match p.symlink_metadata() {
        Ok(m) if m.is_dir() => fs::remove_dir_all(p),
        Ok(_) => fs::remove_file(p),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn holds_repository(dir: &Path) -> io::Result<bool> {
    if dir.join(".git").symlink_metadata().is_ok() {
        return Ok(true);
    }
    for e in fs::read_dir(dir)? {
        let e = e?;
        if e.file_type()?.is_dir() && holds_repository(&e.path())? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn restore(src: &Path, dst: &Path, md: &Metadata) -> io::Result<()> {
    xattr::copy(src, dst);
    File::open(dst)?.set_times(
        FileTimes::new()
            .set_accessed(md.accessed()?)
            .set_modified(md.modified()?),
    )?;
    fs::set_permissions(dst, fs::Permissions::from_mode(md.mode() & 0o7777))
}

impl Copier {
    fn place(&mut self, src: &Path, dst: &Path, holes: &[PathBuf]) -> Result<Placed> {
        let parent_present = dst
            .parent()
            .and_then(|p| p.symlink_metadata().ok())
            .is_some_and(|m| m.is_dir());
        if !parent_present {
            return Ok(Placed::Skipped(NO_PARENT));
        }
        if dst.symlink_metadata().is_ok() {
            return Ok(Placed::Skipped(EXISTS));
        }
        let md = src.symlink_metadata()?;
        if md.is_dir() {
            let canon = util::canon(src);
            if holes.iter().any(|h| h.starts_with(&canon)) || holds_repository(src)? {
                return Ok(Placed::Skipped(NESTED));
            }
        }
        let stage = staged(dst);
        remove_any(&stage)?;
        self.copied_files = 0;
        self.copied_bytes = 0;
        self.dirs.clear();
        let built = self.copy(src, &stage, &md).and_then(|()| {
            std::mem::take(&mut self.dirs)
                .iter()
                .try_for_each(|(s, d, m)| restore(s, d, m))
        });
        if let Err(e) = built {
            let _ = remove_any(&stage);
            return Err(e.into());
        }
        if dst.symlink_metadata().is_ok() {
            let _ = remove_any(&stage);
            return Ok(Placed::Skipped(EXISTS));
        }
        fs::rename(&stage, dst).inspect_err(|_| {
            let _ = remove_any(&stage);
        })?;
        Ok(if self.copied_files > 0 {
            Placed::Copied
        } else {
            Placed::Cloned
        })
    }

    fn copy(&mut self, src: &Path, dst: &Path, md: &Metadata) -> io::Result<()> {
        let kind = md.file_type();
        if kind.is_dir() {
            fs::DirBuilder::new().mode(0o700).create(dst)?;
            for e in fs::read_dir(src)? {
                let e = e?;
                let child = e.path();
                let child_md = child.symlink_metadata()?;
                self.copy(&child, &dst.join(e.file_name()), &child_md)?;
            }
            self.dirs.push((src.to_owned(), dst.to_owned(), md.clone()));
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(src)?, dst)?;
        } else if kind.is_file() {
            self.copy_file(src, dst, md)?;
        }
        Ok(())
    }

    fn copy_file(&mut self, src: &Path, dst: &Path, md: &Metadata) -> io::Result<()> {
        let cloned = self.clone && md.len() >= self.min_size && {
            match reflink::clone_tracked(src, dst, 0o600, md.len()) {
                Ok(()) => true,
                Err(CloneError::Unsupported(_)) => {
                    self.clone = false;
                    false
                }
                Err(CloneError::SourceChanged) => false,
                Err(CloneError::Io(e)) => return Err(e),
            }
        };
        if !cloned {
            let mut from = File::open(src)?;
            let mut to = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(dst)?;
            self.copied_bytes += io::copy(&mut from, &mut to)?;
            self.copied_files += 1;
        }
        restore(src, dst, md)
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod xattr {
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    #[cfg(target_os = "linux")]
    const KEEP: &[u8] = b"user.";
    #[cfg(target_os = "macos")]
    const KEEP: &[u8] = b"";

    #[cfg(target_os = "linux")]
    unsafe fn list(path: &CStr, buf: *mut c_char, len: usize) -> isize {
        libc::llistxattr(path.as_ptr(), buf, len)
    }
    #[cfg(target_os = "linux")]
    unsafe fn get(path: &CStr, name: &CStr, buf: *mut c_void, len: usize) -> isize {
        libc::lgetxattr(path.as_ptr(), name.as_ptr(), buf, len)
    }
    #[cfg(target_os = "linux")]
    unsafe fn set(path: &CStr, name: &CStr, buf: *const c_void, len: usize) -> c_int {
        libc::lsetxattr(path.as_ptr(), name.as_ptr(), buf, len, 0)
    }

    #[cfg(target_os = "macos")]
    const NOFOLLOW: c_int = 0x0001;
    #[cfg(target_os = "macos")]
    unsafe fn list(path: &CStr, buf: *mut c_char, len: usize) -> isize {
        libc::listxattr(path.as_ptr(), buf, len, NOFOLLOW)
    }
    #[cfg(target_os = "macos")]
    unsafe fn get(path: &CStr, name: &CStr, buf: *mut c_void, len: usize) -> isize {
        libc::getxattr(path.as_ptr(), name.as_ptr(), buf, len, 0, NOFOLLOW)
    }
    #[cfg(target_os = "macos")]
    unsafe fn set(path: &CStr, name: &CStr, buf: *const c_void, len: usize) -> c_int {
        libc::setxattr(path.as_ptr(), name.as_ptr(), buf, len, 0, NOFOLLOW)
    }

    pub fn copy(src: &Path, dst: &Path) {
        let (Ok(src), Ok(dst)) = (
            CString::new(src.as_os_str().as_bytes()),
            CString::new(dst.as_os_str().as_bytes()),
        ) else {
            return;
        };
        let size = unsafe { list(&src, std::ptr::null_mut(), 0) };
        if size <= 0 {
            return;
        }
        let mut names = vec![0u8; size as usize];
        let size = unsafe { list(&src, names.as_mut_ptr().cast(), names.len()) };
        if size <= 0 {
            return;
        }
        names.truncate(size as usize);
        for name in names.split(|&b| b == 0).filter(|n| n.starts_with(KEEP)) {
            let Ok(name) = CString::new(name) else {
                continue;
            };
            if name.as_bytes().is_empty() {
                continue;
            }
            let len = unsafe { get(&src, &name, std::ptr::null_mut(), 0) };
            if len < 0 {
                continue;
            }
            let mut value = vec![0u8; len as usize];
            let len = unsafe { get(&src, &name, value.as_mut_ptr().cast(), value.len()) };
            if len >= 0 {
                unsafe { set(&dst, &name, value.as_ptr().cast(), len as usize) };
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod xattr {
    use std::path::Path;

    pub fn copy(_src: &Path, _dst: &Path) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copier(min_size: u64) -> Copier {
        Copier {
            min_size,
            clone: true,
            copied_files: 0,
            copied_bytes: 0,
            dirs: Vec::new(),
        }
    }

    #[test]
    fn covered_matches_the_path_or_an_ignored_parent() {
        let ignored: HashSet<Vec<u8>> = [b"build/".to_vec(), b".env".to_vec()].into();
        assert!(covered(&ignored, b".env"));
        assert!(covered(&ignored, b"build/"));
        assert!(covered(&ignored, b"build/out/a.o"));
        assert!(!covered(&ignored, b"src/.env"));
        assert!(!covered(&ignored, b"builds/x"));
    }

    #[test]
    fn a_leftover_stage_is_replaced_and_an_existing_destination_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dest) = (dir.path().join("src"), dir.path().join("dest"));
        fs::create_dir_all(src.join("cache/deep")).unwrap();
        fs::create_dir_all(&dest).unwrap();
        fs::write(src.join("cache/deep/f"), b"fresh").unwrap();
        let stale = dest.join(".cache.sharetree-include");
        fs::create_dir_all(stale.join("junk")).unwrap();

        let mut c = copier(u64::MAX);
        let placed = c
            .place(&src.join("cache"), &dest.join("cache"), &[])
            .unwrap();
        assert!(matches!(placed, Placed::Copied));
        assert_eq!(fs::read(dest.join("cache/deep/f")).unwrap(), b"fresh");
        assert!(!stale.exists());

        fs::write(src.join("cache/deep/f"), b"changed").unwrap();
        let placed = c
            .place(&src.join("cache"), &dest.join("cache"), &[])
            .unwrap();
        assert!(matches!(placed, Placed::Skipped(EXISTS)));
        assert_eq!(fs::read(dest.join("cache/deep/f")).unwrap(), b"fresh");
    }

    #[test]
    fn a_failed_copy_leaves_nothing_under_either_name() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dest) = (dir.path().join("src"), dir.path().join("dest"));
        fs::create_dir_all(src.join("cache")).unwrap();
        fs::create_dir_all(&dest).unwrap();
        fs::write(src.join("cache/a"), b"a").unwrap();
        fs::write(src.join("cache/z"), b"z").unwrap();
        std::os::unix::fs::symlink("a", src.join("cache/link")).unwrap();
        fs::set_permissions(src.join("cache/z"), fs::Permissions::from_mode(0o0)).unwrap();
        if File::open(src.join("cache/z")).is_ok() {
            return;
        }

        let mut c = copier(u64::MAX);
        assert!(c
            .place(&src.join("cache"), &dest.join("cache"), &[])
            .is_err());
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    }

    #[test]
    fn nested_repositories_and_missing_parents_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dest) = (dir.path().join("src"), dir.path().join("dest"));
        fs::create_dir_all(src.join("tools/inner/.git")).unwrap();
        fs::create_dir_all(&dest).unwrap();

        let mut c = copier(u64::MAX);
        let placed = c
            .place(&src.join("tools"), &dest.join("tools"), &[])
            .unwrap();
        assert!(matches!(placed, Placed::Skipped(NESTED)));
        let placed = c
            .place(&src.join("tools"), &dest.join("a/tools"), &[])
            .unwrap();
        assert!(matches!(placed, Placed::Skipped(NO_PARENT)));
        assert!(!dest.join("tools").exists());
    }
}
