use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
#[cfg(target_os = "macos")]
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

#[cfg(target_os = "macos")]
use crate::reflink;
#[cfg(target_os = "macos")]
use crate::util::Trace;

fn ancestors(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    path.iter()
        .enumerate()
        .filter(|(_, &b)| b == b'/')
        .map(|(i, _)| &path[..i])
}

struct Exact<'a> {
    files: &'a HashSet<&'a [u8]>,
    dirs: HashSet<&'a [u8]>,
}

impl<'a> Exact<'a> {
    fn new(files: &'a HashSet<&'a [u8]>, anchors: &HashSet<&'a [u8]>) -> Self {
        let dirs = anchors.iter().flat_map(|&f| ancestors(f)).collect();
        Self { files, dirs }
    }

    fn walk(&self, dir: &Path, rel: &mut Vec<u8>, found: &mut Vec<Vec<u8>>) -> bool {
        let Ok(entries) = fs::read_dir(dir) else {
            return false;
        };
        let (mut exact, mut subs) = (true, Vec::new());
        for entry in entries {
            let Ok(entry) = entry else { return false };
            let base = rel.len();
            rel.push(b'/');
            rel.extend_from_slice(entry.file_name().as_bytes());
            match entry.file_type() {
                Ok(t) if t.is_dir() && self.dirs.contains(rel.as_slice()) => {
                    if self.walk(&entry.path(), rel, found) {
                        subs.push(rel.clone());
                    } else {
                        exact = false;
                    }
                }
                Ok(t) if t.is_file() && self.files.contains(rel.as_slice()) => {}
                _ => exact = false,
            }
            rel.truncate(base);
        }
        if !exact {
            found.append(&mut subs);
        }
        exact
    }

    fn find(&self, root: &Path) -> Vec<Vec<u8>> {
        let mut found = Vec::new();
        for top in self.dirs.iter().filter(|d| !d.contains(&b'/')) {
            let path = root.join(OsStr::from_bytes(top));
            if self.walk(&path, &mut top.to_vec(), &mut found) {
                found.push(top.to_vec());
            }
        }
        found.sort_unstable();
        found
    }
}

#[cfg(target_os = "macos")]
impl Exact<'_> {
    fn try_clone(&self, donor: &Path, dest: &Path, rel: &[u8]) -> io::Result<()> {
        let name = OsStr::from_bytes(rel);
        let dst = dest.join(name);
        fs::create_dir_all(dst.parent().unwrap_or(dest))?;
        reflink::clone_dir(&donor.join(name), &dst)?;
        if !self.walk(&dst, &mut rel.to_vec(), &mut Vec::new()) {
            return Err(io::Error::other(
                "the clone holds more than the planned files",
            ));
        }
        reset_dirs(&dst)
    }
}

#[cfg(target_os = "macos")]
fn reset_dirs(dir: &Path) -> io::Result<()> {
    reflink::reset_metadata(dir, 0o777)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            reset_dirs(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn clone_dirs(
    donor: &Path,
    dest: &Path,
    files: &HashSet<&[u8]>,
    anchors: &HashSet<&[u8]>,
    trace: &Trace,
) -> HashSet<Vec<u8>> {
    let exact = Exact::new(files, anchors);
    let mut cloned = HashSet::new();
    for rel in exact.find(donor) {
        if crate::interrupt::pending() {
            break;
        }
        let shown = String::from_utf8_lossy(&rel).into_owned();
        match exact.try_clone(donor, dest, &rel) {
            Ok(()) => {
                trace.note(format!("dir clone {shown}"));
                cloned.insert(rel);
            }
            Err(e) => {
                trace.note(format!("cannot clone directory {shown}: {e}"));
                let _ = fs::remove_dir_all(dest.join(OsStr::from_bytes(&rel)));
            }
        }
    }
    cloned
}

#[cfg(target_os = "macos")]
pub fn within(dirs: &HashSet<Vec<u8>>, path: &[u8]) -> bool {
    ancestors(path).any(|d| dirs.contains(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(on_disk: &[&str], planned: &[&str], anchors: &[&str]) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        for f in on_disk {
            let (name, link) = f.split_once("=>").map_or((*f, None), |(n, t)| (n, Some(t)));
            let p = dir.path().join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            match link {
                Some(target) => std::os::unix::fs::symlink(target, p).unwrap(),
                None => fs::write(p, b"x").unwrap(),
            }
        }
        let planned: HashSet<&[u8]> = planned.iter().map(|p| p.as_bytes()).collect();
        let anchors: HashSet<&[u8]> = anchors.iter().map(|p| p.as_bytes()).collect();
        Exact::new(&planned, &anchors)
            .find(dir.path())
            .into_iter()
            .map(|d| String::from_utf8(d).unwrap())
            .collect()
    }

    #[test]
    fn directories_of_planned_files_are_found_outermost() {
        let files = ["src/a/1.bin", "src/a/2.bin", "src/b/3.bin", "bin/tool"];
        assert_eq!(found(&files, &files, &files), ["bin", "src"]);
    }

    #[test]
    fn an_extra_file_holds_back_its_directory_and_parents_but_not_clean_siblings() {
        let planned = ["src/a/1.bin", "src/b/2.bin", "bin/tool"];
        let mut on_disk = planned.to_vec();
        on_disk.push("src/a/notes.txt");
        assert_eq!(found(&on_disk, &planned, &planned), ["bin", "src/b"]);
    }

    #[test]
    fn symlinks_and_unplanned_directories_hold_back_their_parent() {
        let planned = ["swapped/f.bin", "tracked/f.bin", "src/a/1.bin", "bin/tool"];
        let on_disk = [
            "swapped/f.bin=>../bin/tool",
            "tracked/f.bin",
            "tracked/link=>f.bin",
            "src/a/1.bin",
            "src/node_modules/pkg/index.js",
            "bin/tool",
        ];
        assert_eq!(found(&on_disk, &planned, &planned), ["bin", "src/a"]);
    }

    #[test]
    fn small_files_ride_along_only_in_directories_that_hold_an_anchor() {
        let all = [
            "src/a/1.bin",
            "src/a/tiny.txt",
            "src/b/tiny.txt",
            "lone/tiny.txt",
        ];
        let anchors = ["src/a/1.bin"];
        assert_eq!(found(&all, &all, &anchors), ["src/a"]);
    }
}
