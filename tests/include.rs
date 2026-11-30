#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::*;

#[cfg(target_os = "linux")]
fn set_xattr(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    let rc = unsafe {
        libc::setxattr(
            path.as_ptr(),
            c"user.sharetree".as_ptr(),
            b"v1".as_ptr().cast(),
            2,
            0,
        )
    };
    rc == 0
}

#[cfg(target_os = "linux")]
fn get_xattr(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    let mut value = [0u8; 8];
    let n = unsafe {
        libc::getxattr(
            path.as_ptr(),
            c"user.sharetree".as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
        )
    };
    value[..n.max(0) as usize].to_vec()
}

#[cfg(not(target_os = "linux"))]
fn set_xattr(_path: &Path) -> bool {
    false
}

#[cfg(not(target_os = "linux"))]
fn get_xattr(_path: &Path) -> Vec<u8> {
    Vec::new()
}

fn include_repo(sb: &Sandbox, list: &str) -> PathBuf {
    let main = sb.repo("main", &[]);
    write(
        &main.join(".gitignore"),
        b"node_modules/\n.env*\n*.log\nlocal/\n",
    );
    write(&main.join(".worktreeinclude"), list.as_bytes());
    sb.commit_all(&main, "ignores and include list");
    main
}

fn add(sb: &Sandbox, main: &Path, name: &str) -> String {
    sb.sharetree_ok(main, &["add", "--detach", &sb.p(name).to_string_lossy()])
}

#[test]
fn listed_and_ignored_entries_are_placed_and_nothing_else() {
    let sb = Sandbox::home();
    let main = include_repo(&sb, ".env*\nnode_modules/\ntracked.cfg\nvisible.txt\n");
    write(&main.join(".env"), b"SECRET=1\n");
    write(&main.join(".env.local"), b"SECRET=2\n");
    write(&main.join("node_modules/pkg/index.js"), &bytes(1, 5000));
    write(&main.join("tracked.cfg"), b"tracked\n");
    sb.commit_all(&main, "track a listed file");
    write(&main.join("visible.txt"), b"not ignored\n");
    write(&main.join("unlisted.log"), b"ignored but not listed\n");

    let err = add(&sb, &main, "cow");
    let cow = sb.p("cow");
    assert_eq!(fs::read(cow.join(".env")).unwrap(), b"SECRET=1\n");
    assert_eq!(fs::read(cow.join(".env.local")).unwrap(), b"SECRET=2\n");
    assert_eq!(
        fs::read(cow.join("node_modules/pkg/index.js")).unwrap(),
        bytes(1, 5000)
    );
    assert!(!cow.join("visible.txt").exists(), "{err}");
    assert!(!cow.join("unlisted.log").exists(), "{err}");
    assert_eq!(fs::read(cow.join("tracked.cfg")).unwrap(), b"tracked\n");
    assert!(err.contains("sharetree: include:"), "{err}");
    assert!(sb.git(&cow, &["status", "--porcelain"]).is_empty());
    let leftovers: Vec<_> = fs::read_dir(&cow)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .contains("sharetree-include")
        })
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn without_a_list_nothing_changes() {
    let sb = Sandbox::home();
    let main = sb.repo("main", &[]);
    write(&main.join(".gitignore"), b".env\n");
    sb.commit_all(&main, "ignore");
    write(&main.join(".env"), b"SECRET=1\n");
    let err = add(&sb, &main, "cow");
    assert!(!sb.p("cow/.env").exists());
    assert!(!err.contains("include:"), "{err}");
}

#[test]
fn copies_report_entry_count_and_bytes_on_tmpfs() {
    let Some(sb) = Sandbox::tmpfs() else { return };
    let main = include_repo(&sb, ".env\nlocal/\n");
    write(&main.join(".env"), b"SECRET=1\n");
    write(&main.join("local/blob"), &bytes(3, 3000));
    let err = add(&sb, &main, "cow");
    assert_eq!(fs::read(sb.p("cow/local/blob")).unwrap(), bytes(3, 3000));
    assert!(
        err.contains("include: copied 2 entries (2.9 KiB) and cloned 0 entries"),
        "{err}"
    );
}

#[test]
fn reflink_filesystems_clone_large_entries() {
    let Some(sb) = Sandbox::reflink() else { return };
    let main = include_repo(&sb, "local/\n");
    write(&main.join("local/blob"), &bytes(4, 200_000));
    let err = add(&sb, &main, "cow");
    assert_eq!(fs::read(sb.p("cow/local/blob")).unwrap(), bytes(4, 200_000));
    assert!(
        err.contains("include: copied 0 entries (0 B) and cloned 1 entry"),
        "{err}"
    );
}

#[test]
fn existing_destination_is_untouched_and_named() {
    let sb = Sandbox::home();
    let main = sb.repo("main", &[]);
    write(&main.join(".env"), b"old\n");
    sb.commit_all(&main, "track .env");
    sb.git(&main, &["rm", "-q", "--cached", ".env"]);
    write(&main.join(".gitignore"), b".env\n");
    write(&main.join(".worktreeinclude"), b".env\n");
    sb.commit_all(&main, "untrack .env");
    write(&main.join(".env"), b"new\n");

    let err = sb.sharetree_ok(
        &main,
        &["add", "--detach", &sb.p("cow").to_string_lossy(), "HEAD~1"],
    );
    assert_eq!(fs::read(sb.p("cow/.env")).unwrap(), b"old\n");
    assert!(
        err.contains("include: skipped .env (destination already exists)"),
        "{err}"
    );
}

#[test]
fn entries_without_a_parent_directory_are_skipped() {
    let sb = Sandbox::home();
    let main = sb.repo("main", &[]);
    write(&main.join(".gitignore"), b"cfg/local.json\n");
    write(&main.join(".worktreeinclude"), b"cfg/local.json\n");
    let before_cfg = sb.commit_all(&main, "list");
    write(&main.join("cfg/a.txt"), b"tracked later\n");
    sb.commit_all(&main, "add cfg");
    write(&main.join("cfg/local.json"), b"{}\n");

    let err = sb.sharetree_ok(
        &main,
        &[
            "add",
            "--detach",
            &sb.p("cow").to_string_lossy(),
            &before_cfg,
        ],
    );
    assert!(!sb.p("cow/cfg").exists(), "{err}");
    assert!(
        err.contains(
            "include: skipped cfg/local.json (its parent directory is not in the worktree)"
        ),
        "{err}"
    );
}

#[test]
fn nested_repositories_and_worktrees_are_skipped() {
    let sb = Sandbox::home();
    let main = include_repo(&sb, "tools/\nagents/\n.env\n");
    write(&main.join(".gitignore"), b"tools/\nagents/\n.env\n");
    sb.commit_all(&main, "ignore dirs");
    write(&main.join(".env"), b"SECRET=1\n");
    let tools = main.join("tools/inner");
    fs::create_dir_all(&tools).unwrap();
    sb.git(&tools, &["init", "-q"]);
    write(&tools.join("f"), b"x");
    fs::create_dir_all(main.join("agents")).unwrap();
    sb.git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            &main.join("agents/w1").to_string_lossy(),
        ],
    );

    let err = add(&sb, &main, "cow");
    assert_eq!(fs::read(sb.p("cow/.env")).unwrap(), b"SECRET=1\n");
    assert!(!sb.p("cow/tools").exists() && !sb.p("cow/agents").exists());
    for dir in ["tools", "agents"] {
        assert!(
            err.contains(&format!(
                "include: skipped {dir} (it holds a nested repository or another worktree)"
            )),
            "{err}"
        );
    }
}

#[test]
fn modes_mtimes_and_xattrs_are_kept() {
    let sb = Sandbox::home();
    let main = include_repo(&sb, ".env\nlocal/\n");
    write(&main.join(".env"), b"SECRET=1\n");
    fs::set_permissions(main.join(".env"), fs::Permissions::from_mode(0o440)).unwrap();
    write(&main.join("local/tool"), &bytes(5, 4000));
    fs::set_permissions(main.join("local/tool"), fs::Permissions::from_mode(0o751)).unwrap();
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for f in [".env", "local/tool"] {
        fs::File::open(main.join(f))
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(old))
            .unwrap();
    }
    let xattr = set_xattr(&main.join(".env"));

    add(&sb, &main, "cow");
    let cow = sb.p("cow");
    for (f, mode) in [(".env", 0o440), ("local/tool", 0o751)] {
        let md = fs::metadata(cow.join(f)).unwrap();
        assert_eq!(md.mode() & 0o7777, mode, "{f}");
        assert_eq!(md.mtime(), 1_700_000_000, "{f}");
    }
    if xattr {
        assert_eq!(get_xattr(&cow.join(".env")), b"v1");
    }
}

#[test]
fn post_checkout_hook_sees_the_included_file() {
    let Some(sb) = Sandbox::reflink() else { return };
    let main = include_repo(&sb, ".env\n");
    write(&main.join(".env"), b"SECRET=1\n");
    let log = sb.p("hook.log");
    let hook = main.join(".git/hooks/post-checkout");
    fs::write(
        &hook,
        format!("#!/bin/sh\ncat .env >> '{}'\n", log.display()),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    add(&sb, &main, "cow");
    assert_eq!(fs::read(&log).unwrap(), b"SECRET=1\n");
}

#[test]
fn a_hook_fallback_runs_plain_git_then_places_the_include_list() {
    let sb = Sandbox::home();
    let main = include_repo(&sb, ".env\n");
    write(&main.join(".env"), b"SECRET=1\n");
    let log = sb.p("hook.log");
    let hooks = main.join(".git/hooks");
    let index_hook = hooks.join("post-index-change");
    write(&index_hook, b"#!/bin/sh\nexit 0\n");
    fs::set_permissions(&index_hook, fs::Permissions::from_mode(0o755)).unwrap();
    let hook = hooks.join("post-checkout");
    write(
        &hook,
        format!(
            "#!/bin/sh\nif [ -e .env ]; then echo present; else echo absent; fi >> '{}'\n",
            log.display()
        )
        .as_bytes(),
    );
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    let err = add(&sb, &main, "cow");
    assert!(
        err.contains("a post-index-change hook is installed; running plain `git worktree add`"),
        "{err}"
    );
    assert_eq!(fs::read_to_string(&log).unwrap(), "absent\n", "{err}");
    let placed = fs::read(sb.p("cow/.env")).unwrap();
    assert_eq!(placed, b"SECRET=1\n", "{err}");
    assert!(err.contains("sharetree: include:"), "{err}");
}

#[test]
fn the_summary_prints_after_include_warm_and_the_hook() {
    let Some(sb) = Sandbox::reflink() else { return };
    let main = include_repo(&sb, ".env\n");
    write(&main.join(".env"), b"SECRET=1\n");
    write(&main.join("node_modules/pkg/index.js"), &bytes(1, 20_000));
    let hook = main.join(".git/hooks/post-checkout");
    write(&hook, b"#!/bin/sh\necho hook-ran >&2\n");
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    let err = sb.sharetree_ok(
        &main,
        &["add", "--warm", "--detach", &sb.p("cow").to_string_lossy()],
    );
    let at = |needle: &str| {
        err.find(needle)
            .unwrap_or_else(|| panic!("no {needle:?} in {err}"))
    };
    let order = [
        at("sharetree: include:"),
        at("sharetree: warm:"),
        at("hook-ran"),
        at("sharetree: reflinked "),
    ];
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{err}");
}

#[test]
fn small_entries_clone_on_reflink_filesystems() {
    let Some(sb) = Sandbox::reflink() else { return };
    let main = include_repo(&sb, ".env\n");
    write(&main.join(".env"), b"SECRET=1\n");
    let err = add(&sb, &main, "cow");
    assert_eq!(fs::read(sb.p("cow/.env")).unwrap(), b"SECRET=1\n");
    assert!(
        err.contains("include: copied 0 entries (0 B) and cloned 1 entry"),
        "{err}"
    );

    let wt = plain_worktree(&sb, &main, "plain");
    let err = include(&sb, &main, &wt);
    assert!(
        err.contains("include: copied 0 entries (0 B) and cloned 1 entry"),
        "{err}"
    );
}

#[test]
fn post_checkout_hook_sees_the_warm_cache_and_the_vetoed_env_stays_vetoed() {
    let Some(sb) = Sandbox::reflink() else { return };
    let main = include_repo(&sb, ".env\n");
    write(&main.join(".env"), b"SECRET=1\n");
    write(&main.join(".env.local"), b"SECRET=2\n");
    write(&main.join("node_modules/pkg/index.js"), &bytes(1, 20_000));
    let log = sb.p("hook.log");
    let hook = main.join(".git/hooks/post-checkout");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\ncat .env >> '{0}'\nls node_modules/pkg >> '{0}'\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    let err = sb.sharetree_ok(
        &main,
        &["add", "--warm", "--detach", &sb.p("cow").to_string_lossy()],
    );
    assert_eq!(fs::read(&log).unwrap(), b"SECRET=1\nindex.js\n", "{err}");
    assert!(sb.p("cow/.env").exists());
    assert!(!sb.p("cow/.env.local").exists());
    assert!(err.contains("warm: skipped .env"), "{err}");
}

#[test]
fn a_failing_include_warns_once_and_keeps_the_worktree() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let sb = Sandbox::home();
    let main = include_repo(&sb, ".env\nlocal/\n");
    write(&main.join(".env"), b"SECRET=1\n");
    write(&main.join("local/locked"), b"x");
    fs::set_permissions(main.join("local/locked"), fs::Permissions::from_mode(0o0)).unwrap();

    let err = add(&sb, &main, "cow");
    let cow = sb.p("cow");
    assert_eq!(
        err.matches("warning: the include list was not fully placed")
            .count(),
        1,
        "{err}"
    );
    assert!(cow.join("src").exists());
    assert!(!cow.join("local").exists());
    assert!(!cow.join(".local.sharetree-include").exists());
    assert_eq!(fs::read(cow.join(".env")).unwrap(), b"SECRET=1\n");
    let list = sb.git(&main, &["worktree", "list", "--porcelain"]);
    assert_eq!(list.matches("worktree ").count(), 2, "{list}");
}

#[test]
fn entries_outside_the_sparse_cone_are_skipped() {
    let sb = Sandbox::home();
    let main = include_repo(&sb, "*.local\n");
    write(&main.join(".gitignore"), b"*.local\n");
    sb.commit_all(&main, "ignore *.local");
    write(&main.join("src/b.local"), b"inside\n");
    write(&main.join("docs/a.local"), b"outside\n");

    let err = sb.sharetree_ok(
        &main,
        &[
            "add",
            "--sparse",
            "src",
            "--detach",
            &sb.p("cow").to_string_lossy(),
        ],
    );
    assert_eq!(fs::read(sb.p("cow/src/b.local")).unwrap(), b"inside\n");
    assert!(!sb.p("cow/docs").exists(), "{err}");
    assert!(
        err.contains("include: skipped docs/a.local (its parent directory is not in the worktree)"),
        "{err}"
    );
}

fn plain_worktree(sb: &Sandbox, main: &Path, name: &str) -> PathBuf {
    let wt = sb.p(name);
    sb.git(
        main,
        &["worktree", "add", "-q", "--detach", &wt.to_string_lossy()],
    );
    wt
}

fn include(sb: &Sandbox, from: &Path, wt: &Path) -> String {
    sb.sharetree_ok(from, &["include", &wt.to_string_lossy()])
}

#[test]
fn include_places_the_list_in_a_plain_git_worktree() {
    let sb = Sandbox::home();
    let main = include_repo(&sb, ".env\nlocal/\n");
    write(&main.join(".env"), b"SECRET=1\n");
    write(&main.join("local/blob"), &bytes(6, 3000));
    let wt = plain_worktree(&sb, &main, "plain");
    assert!(!wt.join(".env").exists());

    let err = include(&sb, &main, &wt);
    assert_eq!(fs::read(wt.join(".env")).unwrap(), b"SECRET=1\n");
    assert_eq!(fs::read(wt.join("local/blob")).unwrap(), bytes(6, 3000));
    assert!(err.contains("include: copied"), "{err}");
    assert!(sb.git(&wt, &["status", "--porcelain"]).is_empty());
}

#[test]
fn include_donor_is_from_else_the_directory_it_runs_in() {
    let sb = Sandbox::home();
    let main = include_repo(&sb, ".env\n");
    write(&main.join(".env"), b"SECRET=1\n");
    let a = plain_worktree(&sb, &main, "a");
    let b = plain_worktree(&sb, &main, "b");

    sb.sharetree_ok(
        &sb.p("."),
        &[
            "include".as_ref(),
            "--from".as_ref(),
            main.as_os_str(),
            a.as_os_str(),
        ],
    );
    assert_eq!(fs::read(a.join(".env")).unwrap(), b"SECRET=1\n");

    include(&sb, &main, &b);
    assert_eq!(fs::read(b.join(".env")).unwrap(), b"SECRET=1\n");

    let c = plain_worktree(&sb, &main, "c");
    sb.sharetree_ok(
        &sb.p("."),
        &[
            "include".to_string(),
            format!("--from={}", main.display()),
            c.display().to_string(),
        ],
    );
    assert_eq!(fs::read(c.join(".env")).unwrap(), b"SECRET=1\n");
}

#[test]
fn include_takes_no_min_size_option() {
    let sb = Sandbox::home();
    let main = include_repo(&sb, ".env\n");
    let wt = plain_worktree(&sb, &main, "plain");
    let out = sb.sharetree(
        &main,
        &[
            "include".as_ref(),
            "--min-size".as_ref(),
            "1".as_ref(),
            wt.as_os_str(),
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown option --min-size"));
}

#[test]
fn a_second_include_changes_nothing_and_reports_nothing_new() {
    let sb = Sandbox::home();
    let main = include_repo(&sb, ".env\nlocal/\n");
    write(&main.join(".env"), b"SECRET=1\n");
    write(&main.join("local/blob"), &bytes(7, 3000));
    let wt = plain_worktree(&sb, &main, "plain");
    include(&sb, &main, &wt);
    write(&wt.join(".env"), b"EDITED\n");
    let before = snapshot(&wt);

    let err = include(&sb, &main, &wt);
    assert_eq!(snapshot(&wt), before);
    assert_eq!(fs::read(wt.join(".env")).unwrap(), b"EDITED\n");
    assert!(!err.contains("copied") && !err.contains("cloned"), "{err}");
}

#[test]
fn include_finishes_or_replaces_a_leftover_staged_entry() {
    let sb = Sandbox::home();
    let main = include_repo(&sb, ".env\nlocal/\n");
    write(&main.join(".env"), b"SECRET=1\n");
    write(&main.join("local/blob"), &bytes(8, 3000));
    let wt = plain_worktree(&sb, &main, "plain");
    write(&wt.join(".local.sharetree-include/junk"), b"half");
    write(&wt.join("..env.sharetree-include"), b"stray");

    include(&sb, &main, &wt);
    assert_eq!(fs::read(wt.join("local/blob")).unwrap(), bytes(8, 3000));
    assert!(!wt.join("local/junk").exists());
    assert!(!wt.join(".local.sharetree-include").exists());
    assert_eq!(fs::read(wt.join(".env")).unwrap(), b"SECRET=1\n");
    assert!(!wt.join("..env.sharetree-include").exists());
}

#[test]
fn include_refuses_a_path_that_is_not_a_worktree_of_the_donor() {
    let sb = Sandbox::home();
    let main = include_repo(&sb, ".env\n");
    write(&main.join(".env"), b"SECRET=1\n");
    let other = sb.repo("other", &[]);
    let missing = sb.p("missing");

    for path in [&other, &missing, &main.join("src")] {
        let out = sb.sharetree(&main, &["include".as_ref(), path.as_os_str()]);
        assert_eq!(out.status.code(), Some(1), "{}", path.display());
        assert!(!String::from_utf8_lossy(&out.stderr).is_empty());
    }
    assert!(!other.join(".env").exists());
}

#[test]
fn the_t3_script_ends_with_included_files_when_add_falls_back_to_git() {
    let sb = Sandbox::home();
    let main = include_repo(&sb, ".env\n");
    write(&main.join(".env"), b"SECRET=1\n");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("integrations/t3/create-worktree.sh");
    let bin = Path::new(BIN).parent().unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let dest = sb.p("t3wt");
    let mut cmd = std::process::Command::new("sh");
    sb.env(&mut cmd);
    let out = cmd
        .arg(&script)
        .current_dir(sb.root())
        .env("PATH", path)
        .env("T3_PROJECT_ROOT", &main)
        .env("T3_WORKTREE_PROJECT_PATH", &dest)
        .env("T3_WORKTREE_BRANCH", "t3/feature")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert_eq!(fs::read(dest.join(".env")).unwrap(), b"SECRET=1\n", "{err}");
}
