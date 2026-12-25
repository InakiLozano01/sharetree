use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use sha1::Digest;

use crate::{git, util};

const DIR: &str = "sharetree-pending";

pub struct Record {
    pub requested: PathBuf,
    pub dest: PathBuf,
    pub head: String,
    pub branch: Option<String>,
}

impl Record {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for field in [
            util::path_to_bytes(&self.requested),
            util::path_to_bytes(&self.dest),
            self.head.clone().into_bytes(),
            self.branch.clone().unwrap_or_default().into_bytes(),
        ] {
            out.extend(field);
            out.push(0);
        }
        out
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let mut fields = bytes.strip_suffix(b"\0")?.split(|&b| b == 0);
        let mut next = || fields.next();
        let record = Self {
            requested: util::bytes_to_path(next()?),
            dest: util::bytes_to_path(next()?),
            head: String::from_utf8(next()?.to_vec()).ok()?,
            branch: Some(String::from_utf8(next()?.to_vec()).ok()?).filter(|b| !b.is_empty()),
        };
        next().is_none().then_some(record)
    }
}

pub struct Pending {
    path: PathBuf,
    file: File,
}

impl Pending {
    pub fn begin(common: &Path, record: &Record) -> Result<Option<Self>> {
        let dir = common.join(DIR);
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let name = sha1::Sha1::digest(util::path_to_bytes(&record.dest));
        let path = dir.join(format!("{name:x}"));
        let file = open(&path, true)?;
        if file.try_lock().is_err() {
            return Ok(None);
        }
        keep_locked_by_children(&file)?;
        let mut pending = Self { path, file };
        pending.write(record)?;
        Ok(Some(pending))
    }

    pub fn write(&mut self, record: &Record) -> Result<()> {
        let mut store = || {
            self.file.set_len(0)?;
            self.file.rewind()?;
            self.file.write_all(&record.encode())
        };
        store().with_context(|| format!("writing {}", self.path.display()))
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = self.file.unlock();
    }
}

fn open(path: &Path, create: bool) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))
}

#[cfg(unix)]
fn keep_locked_by_children(file: &File) -> Result<()> {
    use std::os::fd::AsRawFd;
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, 0) } != 0 {
        return Err(std::io::Error::last_os_error()).context("sharing the pending-add lock");
    }
    Ok(())
}

#[cfg(not(unix))]
fn keep_locked_by_children(_file: &File) -> Result<()> {
    Ok(())
}

pub fn interrupted(common: &Path, requested: &Path) -> Result<Vec<(Pending, Record)>> {
    let dir = common.join(DIR);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    let mut found = Vec::new();
    for entry in entries {
        let path = entry?.path();
        let Ok(mut file) = open(&path, false) else {
            continue;
        };
        let mut bytes = Vec::new();
        if file.try_lock().is_err() || file.read_to_end(&mut bytes).is_err() {
            continue;
        }
        if let Some(record) = Record::decode(&bytes).filter(|r| r.requested == requested) {
            found.push((Pending { path, file }, record));
        }
    }
    Ok(found)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Leftover {
    Complete,
    Unfinished,
    Foreign(String),
}

pub fn inspect(record: &Record) -> Result<Leftover> {
    let dest = &record.dest;
    let head = git::rev_parse_commit(dest, OsStr::new("HEAD"))?;
    if !record.head.is_empty() && head != record.head {
        return Ok(Leftover::Foreign(format!("its HEAD moved to {head}")));
    }
    let index = tempfile::tempdir().context("creating a temporary index")?;
    let run = |args: &[&str]| -> Result<Vec<u8>> {
        let out = git::read_cmd(dest)
            .env("GIT_INDEX_FILE", index.path().join("index"))
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .context("failed to run git")?;
        if !out.status.success() {
            bail!(
                "git {} (in {}): {}",
                args.join(" "),
                dest.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(out.stdout)
    };
    run(&["read-tree", "HEAD"])?;
    let status = run(&[
        "status",
        "--porcelain=v1",
        "-z",
        "--no-renames",
        "--untracked-files=normal",
        "--ignored=traditional",
        "--ignore-submodules=none",
    ])?;
    let mut missing = false;
    for record in git::split_z(&status) {
        let (Some(code), Some(path)) = (record.get(..2), record.get(3..)) else {
            bail!("unexpected Git status record in {}", dest.display());
        };
        let partial = || -> Result<bool> {
            let file = dest.join(util::bytes_to_path(path));
            if !file.symlink_metadata()?.is_file() {
                return Ok(false);
            }
            let spec = [b"HEAD:".as_slice(), path].concat();
            let spec = util::bytes_to_path(&spec);
            let blob = git::output(
                dest,
                &[OsStr::new("cat-file"), "blob".as_ref(), spec.as_ref()],
            )?;
            let written = fs::read(&file)?;
            Ok(written.len() < blob.len() && blob.starts_with(&written))
        };
        match code {
            b" D" => missing = true,
            b" M" if partial()? => missing = true,
            _ => {
                return Ok(Leftover::Foreign(format!(
                    "{} is not from the interrupted checkout",
                    String::from_utf8_lossy(path)
                )))
            }
        }
    }
    Ok(if missing {
        Leftover::Unfinished
    } else {
        Leftover::Complete
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_survives_a_round_trip_and_a_cut_one_is_ignored() {
        for branch in [None, Some("topic/x".to_owned())] {
            let record = Record {
                requested: "/a b/wt".into(),
                dest: "/volume/wt-2".into(),
                head: "0123".into(),
                branch: branch.clone(),
            };
            let bytes = record.encode();
            let back = Record::decode(&bytes).unwrap();
            assert_eq!(back.requested, record.requested);
            assert_eq!(back.dest, record.dest);
            assert_eq!(back.head, record.head);
            assert_eq!(back.branch, branch);
            for end in 0..bytes.len() {
                assert!(Record::decode(&bytes[..end]).is_none(), "{end}");
            }
        }
    }

    #[test]
    fn a_running_add_is_not_reported_as_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let record = Record {
            requested: "/wt".into(),
            dest: "/wt".into(),
            head: "0123".into(),
            branch: None,
        };
        let running = Pending::begin(dir.path(), &record).unwrap().unwrap();
        assert!(interrupted(dir.path(), Path::new("/wt"))
            .unwrap()
            .is_empty());
        assert!(Pending::begin(dir.path(), &record).unwrap().is_none());
        drop(running);
        assert_eq!(fs::read_dir(dir.path().join(DIR)).unwrap().count(), 0);
    }
}
