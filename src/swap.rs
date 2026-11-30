use std::ffi::CString;
use std::fs::{self, File, FileTimes};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::git::ObjectFormat;
use crate::hash;
use crate::reflink::{self, CloneError};

pub enum Swap {
    Shared(Option<fs::Metadata>),
    Already,
    DonorDiffers,
    TargetChanged,
    Stranded(PathBuf),
    Failed(io::Error),
}

pub fn swap_in(
    donor: &Path,
    dst: &Path,
    len: u64,
    want: &[u8],
    fmt: ObjectFormat,
    dry_run: bool,
) -> Swap {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp = dst.with_file_name(format!(
        ".sharetree-swap-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let outcome = attempt(donor, dst, &tmp, len, want, fmt, dry_run).unwrap_or_else(Swap::Failed);
    if !matches!(outcome, Swap::Stranded(_)) {
        let _ = fs::remove_file(&tmp);
    }
    outcome
}

fn attempt(
    donor: &Path,
    dst: &Path,
    tmp: &Path,
    len: u64,
    want: &[u8],
    fmt: ObjectFormat,
    dry_run: bool,
) -> io::Result<Swap> {
    let old = reflink::open_no_follow(dst)?;
    let before = old.metadata()?;
    if !before.is_file() || before.len() != len {
        return Ok(Swap::TargetChanged);
    }
    let source = fs::symlink_metadata(donor)?;
    if (source.dev(), source.ino()) == (before.dev(), before.ino()) || private_size(&old) == Some(0)
    {
        return Ok(Swap::Already);
    }
    if !source.is_file() || source.len() != len || source.dev() != before.dev() {
        return Err(io::Error::other(
            "the donor is not a same-size regular file on this volume",
        ));
    }
    if dry_run {
        return Ok(Swap::Shared(None));
    }

    match reflink::clone_tracked(donor, tmp, 0o666, len) {
        Ok(()) => {}
        Err(CloneError::SourceChanged) => return Ok(Swap::DonorDiffers),
        Err(CloneError::Unsupported(e) | CloneError::Io(e)) => return Err(e),
    }
    let mut clone = reflink::open_no_follow(tmp)?;
    clone.set_permissions(before.permissions())?;
    clone.set_times(FileTimes::new().set_modified(before.modified()?))?;
    if !holds(&mut clone, len, want, fmt) {
        return Ok(Swap::DonorDiffers);
    }
    let staged = identity(&clone.metadata()?);

    exchange(tmp, dst)?;
    if !reflink::open_no_follow(tmp)
        .is_ok_and(|mut swapped_out| holds(&mut swapped_out, len, want, fmt))
    {
        return Ok(match exchange(tmp, dst) {
            Ok(()) => Swap::TargetChanged,
            Err(_) => Swap::Stranded(tmp.to_path_buf()),
        });
    }
    Ok(Swap::Shared(
        clone.metadata().ok().filter(|m| identity(m) == staged),
    ))
}

fn holds(file: &mut File, len: u64, want: &[u8], fmt: ObjectFormat) -> bool {
    file.metadata().is_ok_and(|m| m.is_file() && m.len() == len)
        && hash::blob_oid(file, len, fmt)
            .ok()
            .flatten()
            .is_some_and(|oid| oid == want)
}

fn identity(m: &fs::Metadata) -> (u64, u64, u64, i64, i64, u32, u32) {
    (
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.uid(),
        m.gid(),
    )
}

fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    let cstr = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(io::Error::other);
    let (a, b) = (cstr(a)?, cstr(b)?);
    match unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

fn private_size(file: &File) -> Option<u64> {
    let mut list: libc::attrlist = unsafe { std::mem::zeroed() };
    list.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    list.forkattr = libc::ATTR_CMNEXT_PRIVATESIZE;
    let mut buf = [0u8; 16];
    let rc = unsafe {
        libc::fgetattrlist(
            file.as_raw_fd(),
            (&raw mut list).cast(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            libc::FSOPT_ATTR_CMN_EXTENDED,
        )
    };
    let reported = u32::from_ne_bytes(buf[..4].try_into().ok()?);
    let size = u64::from_ne_bytes(buf[4..12].try_into().ok()?);
    (rc == 0 && reported >= 12).then_some(size)
}
