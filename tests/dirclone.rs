#![cfg(target_os = "macos")]

mod common;

use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Stdio;

use common::*;

fn apfs() -> Option<Sandbox> {
    let sb = Sandbox::home();
    if fs_type(sb.root()) == "apfs" {
        return Some(sb);
    }
    assert_ne!(
        std::env::var("SHARETREE_REQUIRE_APFS").as_deref(),
        Ok("1"),
        "SHARETREE_REQUIRE_APFS=1 requires an APFS fixture at {}",
        sb.root().display()
    );
    eprintln!("SKIP: {} is not APFS", sb.root().display());
    None
}

fn traced_add(sb: &Sandbox, from: &Path, dest: &Path) -> String {
    let out = sb
        .sharetree_cmd(from)
        .env("SHARETREE_TRACE", "1")
        .args(["add", "--detach"])
        .arg(dest)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "sharetree failed: {err}");
    err
}

fn stock_add(sb: &Sandbox, from: &Path, dest: &Path) {
    let dest = dest.to_string_lossy();
    sb.git(from, &["worktree", "add", "-q", "--detach", dest.as_ref()]);
}

fn dir_clones(err: &str) -> Vec<&str> {
    err.lines()
        .filter_map(|l| l.strip_prefix("sharetree: dir clone "))
        .collect()
}

fn xattr_bytes(p: &Path) -> isize {
    let c = CString::new(p.as_os_str().as_bytes()).unwrap();
    unsafe { libc::listxattr(c.as_ptr(), std::ptr::null_mut(), 0, 0) }
}

fn set_xattr(p: &Path) {
    let c = CString::new(p.as_os_str().as_bytes()).unwrap();
    let name = CString::new("sharetree.test").unwrap();
    let rc = unsafe { libc::setxattr(c.as_ptr(), name.as_ptr(), b"v".as_ptr().cast(), 1, 0, 0) };
    assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
}

#[test]
fn clean_directories_are_cloned_whole() {
    let Some(sb) = apfs() else { return };
    let main = sb.repo("main", &[]);
    let err = traced_add(&sb, &main, &sb.p("cow"));
    stock_add(&sb, &main, &sb.p("stock"));
    assert_equivalent(&sb, &sb.p("stock"), &sb.p("cow"));
    assert_eq!(reflinked(&err), 15, "{err}");
    assert_eq!(dir_clones(&err), ["bin", "src"], "{err}");
}

#[test]
fn small_tracked_files_ride_along_in_a_directory_clone() {
    let Some(sb) = apfs() else { return };
    let main = sb.repo("main", &[]);
    write(&main.join("src/mod3/tiny.txt"), b"tiny\n");
    write(&main.join("notes/todo.txt"), b"x\n");
    sb.commit_all(&main, "small files");

    let err = traced_add(&sb, &main, &sb.p("cow"));
    stock_add(&sb, &main, &sb.p("stock"));
    assert_equivalent(&sb, &sb.p("stock"), &sb.p("cow"));
    assert_eq!(reflinked(&err), 16, "{err}");
    assert_eq!(dir_clones(&err), ["bin", "src"], "{err}");
}

#[test]
fn extra_entries_never_leak_into_the_worktree() {
    let Some(sb) = apfs() else { return };
    let main = sb.repo("main", &[]);
    write(&main.join(".gitignore"), b"*.log\n");
    sb.commit_all(&main, "ignore logs");
    write(&main.join("src/mod3/notes.txt"), b"untracked\n");
    write(&main.join("src/mod4/build.log"), b"ignored\n");
    write(&main.join("bin/.DS_Store"), b"finder\n");

    let err = traced_add(&sb, &main, &sb.p("cow"));
    for leaked in ["src/mod3/notes.txt", "src/mod4/build.log", "bin/.DS_Store"] {
        assert!(!sb.p("cow").join(leaked).exists(), "{leaked} leaked\n{err}");
    }
    stock_add(&sb, &main, &sb.p("stock"));
    assert_equivalent(&sb, &sb.p("stock"), &sb.p("cow"));
    assert_eq!(reflinked(&err), 15, "{err}");

    let dirs = dir_clones(&err);
    assert!(dirs.contains(&"src/mod5"), "{err}");
    for held_back in ["src", "src/mod3", "src/mod4", "bin"] {
        assert!(
            !dirs.contains(&held_back),
            "{held_back} cloned whole\n{err}"
        );
    }
}

#[test]
fn failed_verification_inside_a_directory_clone_is_rewritten_by_git() {
    let Some(sb) = apfs() else { return };
    let main = sb.repo("main", &[]);
    sb.git(&main, &["config", "core.trustctime", "false"]);
    sb.git(&main, &["config", "core.checkStat", "minimal"]);
    let f = main.join("src/mod2/data2.bin");
    let mtime = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
    let restore = || {
        fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(mtime))
            .unwrap();
    };
    restore();
    std::thread::sleep(std::time::Duration::from_millis(20));
    sb.git(&main, &["update-index", "--refresh"]);
    let mut data = fs::read(&f).unwrap();
    data[1000] ^= 0xff;
    fs::write(&f, &data).unwrap();
    restore();
    assert_eq!(
        sb.git(&main, &["diff-index", "--name-only", "HEAD"]),
        "",
        "donor must look clean"
    );

    let err = traced_add(&sb, &main, &sb.p("cow"));
    stock_add(&sb, &main, &sb.p("stock"));
    assert_equivalent(&sb, &sb.p("stock"), &sb.p("cow"));
    assert!(err.contains("1 clones failed verification"), "{err}");
    assert_eq!(reflinked(&err), 14, "{err}");
    assert!(dir_clones(&err).contains(&"src"), "{err}");
}

#[test]
fn directory_clones_get_the_metadata_git_would_write() {
    let Some(sb) = apfs() else { return };
    let main = sb.repo("main", &[]);
    let dir = main.join("src/mod1");
    let file = dir.join("data1.bin");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    set_xattr(&file);
    set_xattr(&dir);

    let err = traced_add(&sb, &main, &sb.p("cow"));
    stock_add(&sb, &main, &sb.p("stock"));
    assert_equivalent(&sb, &sb.p("stock"), &sb.p("cow"));
    assert!(dir_clones(&err).contains(&"src"), "{err}");
    for cloned in ["src/mod1", "src/mod1/data1.bin"] {
        assert_eq!(xattr_bytes(&sb.p("cow").join(cloned)), 0, "{cloned}");
    }
}
