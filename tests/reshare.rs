#![cfg(unix)]

mod common;

use std::fs;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::*;

const MIN_SIZE: u64 = 2049;

fn fixture() -> Option<Sandbox> {
    let sb = Sandbox::reflink();
    if std::env::var("SHARETREE_REQUIRE_APFS").as_deref() == Ok("1") {
        assert!(
            sb.is_some(),
            "SHARETREE_REQUIRE_APFS=1 requires an APFS fixture"
        );
    }
    sb
}

fn repo_with_assets(sb: &Sandbox) -> PathBuf {
    let main = sb.repo("main", &[]);
    for i in 0..4u64 {
        write(
            &main.join(format!("assets/blob{i}.bin")),
            &bytes(1000 + i, 256 * 1024),
        );
    }
    sb.commit_all(&main, "assets");
    main
}

fn plain_worktree(sb: &Sandbox, main: &Path, name: &str) -> PathBuf {
    let wt = sb.p(name);
    sb.git(
        main,
        &["worktree", "add", "-q", "--detach", &wt.to_string_lossy()],
    );
    wt
}

fn shareable(sb: &Sandbox, wt: &Path) -> Vec<String> {
    sb.git(wt, &["ls-files", "-z"])
        .split('\0')
        .filter(|rel| !rel.is_empty())
        .filter(|rel| {
            wt.join(rel)
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() >= MIN_SIZE)
        })
        .map(String::from)
        .collect()
}

fn leftovers(sb: &Sandbox, wt: &Path) -> String {
    sb.git(wt, &["ls-files", "--others", "--exclude-standard"])
}

#[cfg(target_os = "macos")]
fn recorded_stat_matches(sb: &Sandbox, wt: &Path, rel: &str) -> bool {
    let md = wt.join(rel).symlink_metadata().unwrap();
    let debug = sb.git(wt, &["ls-files", "--debug", "--", rel]);
    [
        format!("ctime: {}:{}", md.ctime() as u32, md.ctime_nsec() as u32),
        format!("mtime: {}:{}", md.mtime() as u32, md.mtime_nsec() as u32),
        format!("ino: {}", md.ino() as u32),
    ]
    .iter()
    .all(|want| debug.contains(want))
}

fn index_path(sb: &Sandbox, wt: &Path) -> PathBuf {
    PathBuf::from(
        sb.git(
            wt,
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        )
        .trim(),
    )
}

#[cfg(target_os = "macos")]
fn private_size(path: &Path) -> u64 {
    use std::os::unix::ffi::OsStrExt;

    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    let mut list: libc::attrlist = unsafe { std::mem::zeroed() };
    list.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    list.forkattr = libc::ATTR_CMNEXT_PRIVATESIZE;
    let mut buf = [0u8; 16];
    let rc = unsafe {
        libc::getattrlist(
            path.as_ptr(),
            (&raw mut list).cast(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            libc::FSOPT_ATTR_CMN_EXTENDED,
        )
    };
    assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
    u64::from_ne_bytes(buf[4..12].try_into().unwrap())
}

#[cfg(target_os = "macos")]
#[test]
fn reshare_restores_sharing_in_a_worktree_written_by_plain_git() {
    let Some(sb) = fixture() else { return };
    let main = repo_with_assets(&sb);
    let stock = plain_worktree(&sb, &main, "stock");
    let files = shareable(&sb, &stock);
    assert!(files.len() > 15, "{files:?}");
    for rel in &files {
        assert!(private_size(&stock.join(rel)) >= MIN_SIZE, "{rel} before");
    }
    let content = snapshot(&stock);
    let donor_content = snapshot(&main);
    let mtimes: Vec<_> = files
        .iter()
        .map(|rel| stock.join(rel).metadata().unwrap().modified().unwrap())
        .collect();

    let err = sb.sharetree_ok(&stock, &["reshare", "--from", &main.to_string_lossy()]);
    assert!(
        err.contains(&format!("shared {} files", files.len())),
        "{err}"
    );

    for (rel, mtime) in files.iter().zip(&mtimes) {
        let file = stock.join(rel);
        assert_eq!(private_size(&file), 0, "{rel} after");
        assert_eq!(
            &file.metadata().unwrap().modified().unwrap(),
            mtime,
            "{rel}"
        );
        assert!(recorded_stat_matches(&sb, &stock, rel), "{rel}");
    }
    assert_eq!(snapshot(&stock), content);
    assert_eq!(snapshot(&main), donor_content);
    assert_eq!(leftovers(&sb, &stock), "");
    assert!(sb
        .git_raw(&stock, &["diff-files", "--quiet"])
        .status
        .success());
    assert_eq!(sb.git(&stock, &["status", "--porcelain", "-uno"]), "");

    let err = sb.sharetree_ok(&stock, &["reshare"]);
    assert!(
        err.contains("shared 0 files") && err.contains(&format!("{} already shared", files.len())),
        "{err}"
    );

    fs::write(stock.join("big.bin"), b"private to stock").unwrap();
    assert_eq!(snapshot(&main), donor_content);
}

#[cfg(target_os = "macos")]
#[test]
fn reshare_all_restores_sharing_in_every_plain_git_worktree() {
    let Some(sb) = fixture() else { return };
    let main = repo_with_assets(&sb);
    let worktrees = [
        plain_worktree(&sb, &main, "first"),
        plain_worktree(&sb, &main, "second"),
    ];
    let files = shareable(&sb, &main);

    let err = sb.sharetree_ok(&main, &["reshare", "--all"]);
    assert!(
        err.contains(&format!("shared {} files", files.len() * worktrees.len())),
        "{err}"
    );
    for wt in &worktrees {
        for rel in &files {
            assert_eq!(private_size(&wt.join(rel)), 0, "{} {rel}", wt.display());
            assert!(
                recorded_stat_matches(&sb, wt, rel),
                "{} {rel}",
                wt.display()
            );
        }
        assert_eq!(leftovers(&sb, wt), "");
        assert!(sb.git_raw(wt, &["diff-files", "--quiet"]).status.success());
    }
}

#[test]
fn reshare_leaves_a_target_modified_after_git_last_looked() {
    let Some(sb) = fixture() else { return };
    let main = repo_with_assets(&sb);
    sb.git(&main, &["config", "core.trustctime", "false"]);
    let stock = plain_worktree(&sb, &main, "stock");
    let files = shareable(&sb, &stock);

    let index = fs::File::options()
        .write(true)
        .open(index_path(&sb, &stock))
        .unwrap();
    let later = SystemTime::now() + Duration::from_secs(3600);
    index
        .set_times(fs::FileTimes::new().set_modified(later))
        .unwrap();

    let victim = stock.join("assets/blob0.bin");
    let before = victim.metadata().unwrap();
    let mut edited = fs::read(&victim).unwrap();
    edited[0] ^= 0xff;
    {
        let mut file = fs::File::options().write(true).open(&victim).unwrap();
        file.write_all(&edited).unwrap();
        file.set_times(fs::FileTimes::new().set_modified(before.modified().unwrap()))
            .unwrap();
    }
    assert_eq!(
        sb.git(&stock, &["status", "--porcelain", "-uno"]),
        "",
        "git must still believe the edited file is clean"
    );

    let err = sb.sharetree_ok(&stock, &["reshare", "--from", &main.to_string_lossy()]);
    assert!(err.contains("1 differ"), "{err}");
    assert!(
        err.contains(&format!("shared {} files", files.len() - 1)),
        "{err}"
    );
    assert_eq!(fs::read(&victim).unwrap(), edited);
    assert_eq!(victim.metadata().unwrap().ino(), before.ino());
    assert_eq!(leftovers(&sb, &stock), "");
    assert_eq!(
        fs::read(main.join("assets/blob0.bin")).unwrap(),
        bytes(1000, 256 * 1024)
    );
}

#[test]
fn reshare_dry_run_changes_nothing() {
    let Some(sb) = fixture() else { return };
    let main = repo_with_assets(&sb);
    let stock = plain_worktree(&sb, &main, "stock");
    let files = shareable(&sb, &stock);
    let identities = |wt: &Path| -> Vec<(u64, i64, i64)> {
        files
            .iter()
            .map(|rel| {
                let md = wt.join(rel).metadata().unwrap();
                (md.ino(), md.ctime(), md.ctime_nsec())
            })
            .collect()
    };
    let before = identities(&stock);
    let index = fs::read(index_path(&sb, &stock)).unwrap();

    let err = sb.sharetree_ok(
        &stock,
        &["reshare", "--dry-run", "--from", &main.to_string_lossy()],
    );
    assert!(
        err.contains(&format!("dry run found {} candidate files", files.len())),
        "{err}"
    );
    assert_eq!(identities(&stock), before);
    assert_eq!(fs::read(index_path(&sb, &stock)).unwrap(), index);
    assert_eq!(leftovers(&sb, &stock), "");
}
