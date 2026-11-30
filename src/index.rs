use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};
use sha1::Digest;

use crate::git::ObjectFormat;
#[cfg(any(unix, windows))]
use crate::{git, hash, reflink, util};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Stat {
    ctime_s: u32,
    ctime_ns: u32,
    mtime_s: u32,
    mtime_ns: u32,
    dev: u32,
    ino: u32,
    uid: u32,
    gid: u32,
    size: u32,
}

#[cfg(unix)]
impl Stat {
    fn from_metadata(m: &std::fs::Metadata) -> Stat {
        use std::os::unix::fs::MetadataExt;
        Stat {
            ctime_s: m.ctime() as u32,
            ctime_ns: m.ctime_nsec() as u32,
            mtime_s: m.mtime() as u32,
            mtime_ns: m.mtime_nsec() as u32,
            dev: m.dev() as u32,
            ino: m.ino() as u32,
            uid: m.uid(),
            gid: m.gid(),
            size: m.size() as u32,
        }
    }
}

#[cfg(windows)]
impl Stat {
    fn from_metadata(m: &std::fs::Metadata) -> Stat {
        use std::os::windows::fs::MetadataExt;
        Stat::from_windows_times(m.creation_time(), m.last_write_time(), m.file_size())
    }
}

#[cfg(any(windows, test))]
const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;

#[cfg(any(windows, test))]
fn filetime_to_unix(ft: u64) -> (i64, u32) {
    let t = ft as i64 - EPOCH_DIFF_100NS;
    (
        t.div_euclid(10_000_000),
        (t.rem_euclid(10_000_000) * 100) as u32,
    )
}

#[cfg(any(windows, test))]
impl Stat {
    fn from_windows_times(creation: u64, last_write: u64, size: u64) -> Self {
        let (cs, cns) = filetime_to_unix(creation);
        let (ms, mns) = filetime_to_unix(last_write);
        Self {
            ctime_s: cs as u32,
            ctime_ns: cns,
            mtime_s: ms as u32,
            mtime_ns: mns,
            size: size as u32,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug)]
struct IndexEntry {
    path: Vec<u8>,
    mode: u32,
    oid: Vec<u8>,
    stat: Stat,
}

#[cfg(any(unix, windows))]
pub struct VerifiedClone {
    entry: IndexEntry,
    size: u64,
}

#[cfg(any(unix, windows))]
pub fn verify_clone(
    worktree: &Path,
    path: &[u8],
    target: &git::Entry,
    fmt: ObjectFormat,
) -> Option<VerifiedClone> {
    let full = worktree.join(util::bytes_to_path(path));
    let verify = || {
        let want = hex_to_raw(&target.oid)?;
        if !target.is_regular() || want.len() != fmt.raw_len() {
            return None;
        }
        let mut file = reflink::open_no_follow(&full).ok()?;
        let before = file.metadata().ok()?;
        let stat = clone_stat(&before, target.size, target.mode)?;
        if hash::blob_oid(&mut file, target.size, fmt).ok()?? != want {
            return None;
        }
        let after = file.metadata().ok()?;
        if clone_stat(&after, target.size, target.mode) != Some(stat) {
            return None;
        }
        Some(VerifiedClone {
            entry: IndexEntry {
                path: path.to_vec(),
                mode: target.mode,
                oid: want,
                stat,
            },
            size: target.size,
        })
    };
    let verified = verify();
    if verified.is_none() {
        let _ = fs::remove_file(full);
    }
    verified
}

#[cfg(any(unix, windows))]
fn clone_stat(metadata: &fs::Metadata, size: u64, mode: u32) -> Option<Stat> {
    (reflink::is_plain_file(metadata)
        && metadata.len() == size
        && util::exec_bit_matches(metadata, mode == git::MODE_EXEC))
    .then(|| Stat::from_metadata(metadata))
}

#[cfg(any(unix, windows))]
#[derive(Default)]
pub struct SeededIndex {
    pub entries: usize,
    pub bytes: u64,
}

#[cfg(any(unix, windows))]
pub fn seed_worktree(
    worktree: &Path,
    verified: Vec<VerifiedClone>,
    fmt: ObjectFormat,
) -> Result<SeededIndex> {
    let mut seeded = SeededIndex::default();
    let mut entries = Vec::with_capacity(verified.len());
    for VerifiedClone { entry, size } in verified {
        let full = worktree.join(util::bytes_to_path(&entry.path));
        let still = fs::symlink_metadata(&full)
            .ok()
            .and_then(|md| clone_stat(&md, size, entry.mode));
        if still == Some(entry.stat) {
            seeded.bytes += size;
            entries.push(entry);
        } else {
            let _ = fs::remove_file(full);
        }
    }
    seeded.entries = entries.len();
    if !entries.is_empty() {
        write(&git::git_path(worktree, "index")?, &mut entries, fmt)?;
    }
    Ok(seeded)
}

const NAME_MASK: usize = 0x0fff;

fn encode(entries: &mut [IndexEntry], fmt: ObjectFormat) -> Result<Vec<u8>> {
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    for w in entries.windows(2) {
        if w[0].path == w[1].path {
            bail!(
                "duplicate index entry {:?}",
                String::from_utf8_lossy(&w[0].path)
            );
        }
    }
    let mut buf = Vec::with_capacity(12 + entries.len() * 96);
    buf.extend_from_slice(b"DIRC");
    buf.extend_from_slice(&2u32.to_be_bytes());
    buf.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    for e in entries.iter() {
        if e.oid.len() != fmt.raw_len() {
            bail!(
                "object id length {} does not match the repository format",
                e.oid.len()
            );
        }
        let start = buf.len();
        let s = &e.stat;
        for v in [
            s.ctime_s, s.ctime_ns, s.mtime_s, s.mtime_ns, s.dev, s.ino, e.mode, s.uid, s.gid,
            s.size,
        ] {
            buf.extend_from_slice(&v.to_be_bytes());
        }
        buf.extend_from_slice(&e.oid);
        let flags = e.path.len().min(NAME_MASK) as u16;
        buf.extend_from_slice(&flags.to_be_bytes());
        buf.extend_from_slice(&e.path);
        buf.push(0);
        while (buf.len() - start) % 8 != 0 {
            buf.push(0);
        }
    }
    match fmt {
        ObjectFormat::Sha1 => {
            let sum = sha1::Sha1::digest(&buf);
            buf.extend_from_slice(&sum);
        }
        ObjectFormat::Sha256 => {
            let sum = sha2::Sha256::digest(&buf);
            buf.extend_from_slice(&sum);
        }
    }
    Ok(buf)
}

fn write(path: &Path, entries: &mut [IndexEntry], fmt: ObjectFormat) -> Result<()> {
    let data = encode(entries, fmt)?;
    let mut lock = path.as_os_str().to_owned();
    lock.push(".lock");
    let lock = std::path::PathBuf::from(lock);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock)
        .with_context(|| format!("create {}", lock.display()))?;
    let res = (|| -> Result<()> {
        match fs::symlink_metadata(path) {
            Ok(_) => bail!("{} already exists", path.display()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("inspect {}", path.display())),
        }
        f.write_all(&data).context("write index.lock")
    })();
    drop(f);
    if let Err(e) = res {
        let _ = std::fs::remove_file(&lock);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&lock, path) {
        let _ = std::fs::remove_file(&lock);
        return Err(e).context("rename index.lock");
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
pub fn restat(worktree: &Path, updates: &[(Vec<u8>, Vec<u8>, fs::Metadata)]) -> Result<usize> {
    let Some(raw) = updates.first().map(|u| u.1.len()) else {
        return Ok(0);
    };
    let Some(fmt) = ObjectFormat::from_raw_len(raw) else {
        bail!("unsupported object id length {raw}");
    };
    let index = git::git_path(worktree, "index")?;
    let mut lock = index.as_os_str().to_owned();
    lock.push(".lock");
    let lock = std::path::PathBuf::from(lock);
    let mut file = lock_index(&lock)?;
    let patched = (|| -> Result<usize> {
        let mut data = fs::read(&index).with_context(|| format!("read {}", index.display()))?;
        let stats: std::collections::HashMap<&[u8], (&[u8], Stat)> = updates
            .iter()
            .filter(|u| u.1.len() == raw)
            .map(|(path, oid, md)| (path.as_slice(), (oid.as_slice(), Stat::from_metadata(md))))
            .collect();
        let Some(patched) = patch_stats(&mut data, raw, &stats) else {
            bail!("unrecognized index format in {}", index.display());
        };
        if patched > 0 {
            let body = data.len() - raw;
            let sum = match fmt {
                ObjectFormat::Sha1 => sha1::Sha1::digest(&data[..body]).to_vec(),
                ObjectFormat::Sha256 => sha2::Sha256::digest(&data[..body]).to_vec(),
            };
            data[body..].copy_from_slice(&sum);
            file.write_all(&data).context("write index.lock")?;
        }
        Ok(patched)
    })();
    drop(file);
    let patched = match patched {
        Ok(n) if n > 0 => n,
        other => {
            let _ = fs::remove_file(&lock);
            return other;
        }
    };
    if let Err(e) = fs::rename(&lock, &index) {
        let _ = fs::remove_file(&lock);
        return Err(e).context("rename index.lock");
    }
    Ok(patched)
}

#[cfg(any(target_os = "macos", test))]
fn lock_index(lock: &Path) -> Result<fs::File> {
    let mut retries = 0;
    loop {
        match OpenOptions::new().write(true).create_new(true).open(lock) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && retries < 10 => {
                retries += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            opened => return opened.with_context(|| format!("create {}", lock.display())),
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn patch_stats(
    data: &mut [u8],
    raw: usize,
    updates: &std::collections::HashMap<&[u8], (&[u8], Stat)>,
) -> Option<usize> {
    let be32 = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
    };
    let (version, count) = (be32(4)?, be32(8)?);
    if data.get(..4)? != b"DIRC" || !(2..=4).contains(&version) {
        return None;
    }
    let (mut at, mut path, mut patched) = (12, Vec::new(), 0);
    for _ in 0..count {
        let start = at;
        let oid = start + 40;
        let flags = u16::from_be_bytes(data.get(oid + raw..oid + raw + 2)?.try_into().ok()?);
        let mut name = oid + raw + 2;
        if version > 2 && flags & 0x4000 != 0 {
            name += 2;
        }
        if version == 4 {
            let (strip, used) = offset_varint(data.get(name..)?)?;
            name += used;
            let len = data.get(name..)?.iter().position(|&b| b == 0)?;
            path.truncate(path.len().checked_sub(strip)?);
            path.extend_from_slice(&data[name..name + len]);
            at = name + len + 1;
        } else {
            let len = match usize::from(flags & 0xfff) {
                0xfff => data.get(name..)?.iter().position(|&b| b == 0)?,
                len => len,
            };
            path.clear();
            path.extend_from_slice(data.get(name..name + len)?);
            at = start + ((name - start + len + 8) & !7);
        }
        let Some((want, s)) = updates.get(path.as_slice()) else {
            continue;
        };
        if flags & 0x3000 != 0 || data.get(oid..oid + raw)? != *want {
            continue;
        }
        for (offset, value) in [
            (0, s.ctime_s),
            (4, s.ctime_ns),
            (8, s.mtime_s),
            (12, s.mtime_ns),
            (16, s.dev),
            (20, s.ino),
            (28, s.uid),
            (32, s.gid),
            (36, s.size),
        ] {
            data.get_mut(start + offset..start + offset + 4)?
                .copy_from_slice(&value.to_be_bytes());
        }
        patched += 1;
    }
    Some(patched)
}

#[cfg(any(target_os = "macos", test))]
fn offset_varint(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut byte = *bytes.first()?;
    let (mut value, mut used) = (usize::from(byte & 0x7f), 1);
    while byte & 0x80 != 0 {
        byte = *bytes.get(used)?;
        used += 1;
        value = ((value + 1) << 7) | usize::from(byte & 0x7f);
    }
    Some((value, used))
}

pub(crate) fn hex_to_raw(hex: &str) -> Option<Vec<u8>> {
    let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|&[a, b]| Some(((a as char).to_digit(16)? * 16 + (b as char).to_digit(16)?) as u8))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_sorted_padded_and_checksummed() {
        let mut v = vec![
            IndexEntry {
                path: b"b".to_vec(),
                mode: 0o100644,
                oid: vec![1; 20],
                stat: Stat::default(),
            },
            IndexEntry {
                path: b"a/c".to_vec(),
                mode: 0o100755,
                oid: vec![2; 20],
                stat: Stat::default(),
            },
        ];
        let data = encode(&mut v, ObjectFormat::Sha1).unwrap();
        assert_eq!(&data[..4], b"DIRC");
        assert_eq!(u32::from_be_bytes(data[8..12].try_into().unwrap()), 2);
        assert_eq!(&data[12 + 62..12 + 65], b"a/c");
        assert_eq!((data.len() - 12 - 20) % 8, 0);
        let body = &data[..data.len() - 20];
        assert_eq!(
            &data[data.len() - 20..],
            sha1::Sha1::digest(body).as_slice()
        );
    }

    #[test]
    fn rejects_wrong_oid_length() {
        let mut v = vec![IndexEntry {
            path: b"x".to_vec(),
            mode: 0o100644,
            oid: vec![0; 20],
            stat: Stat::default(),
        }];
        assert!(encode(&mut v, ObjectFormat::Sha256).is_err());
    }

    #[test]
    fn hex_round_trip() {
        assert_eq!(hex_to_raw("00ff10"), Some(vec![0, 255, 16]));
        assert_eq!(hex_to_raw("0"), None);
        assert_eq!(hex_to_raw("00é1"), None);
        assert_eq!(hex_to_raw("0€"), None);
    }

    #[cfg(unix)]
    fn replace_file(root: &Path, rel: &str, data: &[u8]) {
        let tmp = root.join("replacement.tmp");
        fs::write(&tmp, data).unwrap();
        fs::rename(tmp, root.join(rel)).unwrap();
    }

    #[cfg(unix)]
    fn stale(root: &Path) -> Vec<String> {
        let out = git::output(root, &["diff-files", "--name-only"]).unwrap();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(String::from)
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn restat_records_only_the_replaced_files_it_was_told_about() {
        for (version, object_format) in [("2", "sha1"), ("4", "sha1"), ("2", "sha256")] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            git::output(
                root,
                &["init", "-q", &format!("--object-format={object_format}")],
            )
            .unwrap();
            let files = [
                ("a.txt", "first\n"),
                ("sub/b.txt", "second\n"),
                ("sub/c.txt", "third\n"),
                ("ext.txt", "extended flags\n"),
            ];
            fs::create_dir(root.join("sub")).unwrap();
            for (name, data) in files {
                fs::write(root.join(name), data).unwrap();
            }
            git::output(root, &["add", "-A"]).unwrap();
            git::output(root, &["update-index", "--skip-worktree", "ext.txt"]).unwrap();
            git::output(root, &["update-index", "--index-version", version]).unwrap();
            git::output(
                root,
                &[
                    "update-index",
                    "--untracked-cache",
                    "--force-untracked-cache",
                ],
            )
            .unwrap();
            git::output(root, &["status", "--porcelain"]).unwrap();
            let staged = git::output(root, &["ls-files", "-s", "-z"]).unwrap();

            for (name, data) in files {
                replace_file(root, name, data.as_bytes());
            }
            assert_eq!(stale(root), ["a.txt", "sub/b.txt", "sub/c.txt"]);

            let oid = |name: &str| {
                let hex = git::output_str(root, &["rev-parse", &format!(":{name}")]).unwrap();
                hex_to_raw(&hex).unwrap()
            };
            let update = |name: &str, oid: Vec<u8>| {
                (
                    name.as_bytes().to_vec(),
                    oid,
                    fs::symlink_metadata(root.join(name)).unwrap(),
                )
            };
            fs::write(root.join("not-tracked"), "untracked\n").unwrap();
            let mut other = oid("sub/c.txt");
            other[0] ^= 1;
            let updates = [
                update("a.txt", oid("a.txt")),
                update("ext.txt", oid("ext.txt")),
                update("sub/b.txt", oid("sub/b.txt")),
                update("sub/c.txt", other),
                update("not-tracked", oid("a.txt")),
            ];
            assert_eq!(
                restat(root, &updates).unwrap(),
                3,
                "{version} {object_format}"
            );

            assert_eq!(stale(root), ["sub/c.txt"], "{version} {object_format}");
            let debug = git::output_str(root, &["ls-files", "--debug", "ext.txt"]).unwrap();
            let ino = std::os::unix::fs::MetadataExt::ino(&updates[1].2);
            assert!(debug.contains(&format!("ino: {ino}")), "{debug}");
            assert_eq!(
                git::output(root, &["ls-files", "-s", "-z"]).unwrap(),
                staged
            );
            assert!(!git::git_path(root, "index.lock").unwrap().exists());
            git::output(root, &["fsck", "--no-dangling"]).unwrap();
            git::output(root, &["status", "--porcelain"]).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn restat_leaves_the_index_alone_while_another_process_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git::output(root, &["init", "-q"]).unwrap();
        fs::write(root.join("a.txt"), "first\n").unwrap();
        git::output(root, &["add", "-A"]).unwrap();
        replace_file(root, "a.txt", b"first\n");
        let index = git::git_path(root, "index").unwrap();
        let before = fs::read(&index).unwrap();
        let lock = git::git_path(root, "index.lock").unwrap();
        fs::write(&lock, b"held by git").unwrap();
        let oid = git::output_str(root, &["rev-parse", ":a.txt"]).unwrap();

        let updates = [(
            b"a.txt".to_vec(),
            hex_to_raw(&oid).unwrap(),
            fs::symlink_metadata(root.join("a.txt")).unwrap(),
        )];
        assert!(restat(root, &updates).is_err());
        assert_eq!(fs::read(&index).unwrap(), before);
        assert_eq!(fs::read(&lock).unwrap(), b"held by git");
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn seeded_index_contains_only_verified_unchanged_clones() {
        for fmt in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let object_format = match fmt {
                ObjectFormat::Sha1 => "--object-format=sha1",
                ObjectFormat::Sha256 => "--object-format=sha256",
            };
            git::output(root, &["init", object_format]).unwrap();
            let good = b"hello\n";
            let oid =
                git::output_with_input(root, &["hash-object", "-w", "--stdin"], good).unwrap();
            let oid = std::str::from_utf8(git::trim_nl(&oid)).unwrap().to_string();
            let target = git::Entry {
                oid: oid.clone(),
                mode: git::MODE_REGULAR,
                size: good.len() as u64,
            };
            fs::write(root.join("same"), good).unwrap();
            fs::write(root.join("changed"), good).unwrap();
            fs::write(root.join("wrong"), b"world\n").unwrap();

            assert!(verify_clone(root, b"wrong", &target, fmt).is_none());
            assert!(!root.join("wrong").exists());
            let unchanged = verify_clone(root, b"same", &target, fmt).unwrap();
            let changed = verify_clone(root, b"changed", &target, fmt).unwrap();
            fs::write(root.join("changed"), b"different size\n").unwrap();

            let seeded = seed_worktree(root, vec![unchanged, changed], fmt).unwrap();
            assert_eq!(seeded.entries, 1);
            assert_eq!(seeded.bytes, good.len() as u64);
            assert!(!root.join("changed").exists());
            assert_eq!(
                git::ls_files_stage(root).unwrap(),
                vec![(b"same".to_vec(), git::MODE_REGULAR, oid)]
            );
        }
    }

    #[test]
    fn existing_git_index_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index");
        fs::write(&path, b"existing index").unwrap();
        assert!(write(&path, &mut [], ObjectFormat::Sha1).is_err());
        assert_eq!(fs::read(path).unwrap(), b"existing index");
        assert!(!dir.path().join("index.lock").exists());
    }

    #[test]
    fn filetimes_map_like_git_for_windows() {
        let epoch = EPOCH_DIFF_100NS as u64;
        assert_eq!(filetime_to_unix(epoch), (0, 0));
        let ft = epoch + 1_767_225_600 * 10_000_000 + 1_234_567;
        assert_eq!(filetime_to_unix(ft), (1_767_225_600, 123_456_700));
        assert_eq!(filetime_to_unix(epoch - 1), (-1, 999_999_900));

        let stat = Stat::from_windows_times(ft, ft + 10_000_000, (5 << 32) + 7);
        assert_eq!((stat.ctime_s, stat.ctime_ns), (1_767_225_600, 123_456_700));
        assert_eq!(stat.mtime_s, 1_767_225_601);
        assert_eq!((stat.dev, stat.ino, stat.uid, stat.gid), (0, 0, 0, 0));
        assert_eq!(stat.size, 7, "truncated to 32 bits like git");
    }
}
