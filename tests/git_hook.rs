#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::*;

fn repo(sb: &Sandbox) -> PathBuf {
    let main = sb.repo("main", &[]);
    write(&main.join(".gitignore"), b".env*\n");
    write(&main.join(".worktreeinclude"), b".env*\n");
    sb.commit_all(&main, "include list");
    write(&main.join(".env"), b"SECRET=1\n");
    main
}

fn setup(sb: &Sandbox, main: &Path, args: &[&str]) -> String {
    let out = sb.sharetree(main, &[&["setup", "git-hook"], args].concat());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn install(sb: &Sandbox, main: &Path) -> String {
    setup(sb, main, &[])
}

fn hook_path(sb: &Sandbox, main: &Path) -> PathBuf {
    PathBuf::from(
        sb.git(
            main,
            &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
        )
        .trim(),
    )
    .join("post-checkout")
}

fn plain_add(sb: &Sandbox, main: &Path, name: &str) -> PathBuf {
    let wt = sb.p(name);
    sb.git(
        main,
        &["worktree", "add", "-q", "--detach", &wt.to_string_lossy()],
    );
    wt
}

fn user_hook(sb: &Sandbox, main: &Path, body: &str) -> (PathBuf, Vec<u8>) {
    let hook = hook_path(sb, main);
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let script = format!("#!/bin/sh\n{body}\n").into_bytes();
    fs::write(&hook, &script).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o750)).unwrap();
    (hook, script)
}

#[test]
fn plain_worktree_add_receives_included_files() {
    let sb = Sandbox::home();
    let main = repo(&sb);
    let before = plain_add(&sb, &main, "before");
    assert!(!before.join(".env").exists());

    install(&sb, &main);
    let wt = plain_add(&sb, &main, "after");
    assert_eq!(fs::read(wt.join(".env")).unwrap(), b"SECRET=1\n");
}

#[test]
fn switch_and_checkout_trigger_nothing() {
    let sb = Sandbox::home();
    let main = repo(&sb);
    install(&sb, &main);
    let wt = plain_add(&sb, &main, "wt");
    fs::remove_file(wt.join(".env")).unwrap();

    sb.git(&wt, &["switch", "-q", "-c", "topic"]);
    sb.git(&wt, &["switch", "-q", "--detach", "HEAD"]);
    sb.git(&wt, &["checkout", "-q", "topic"]);
    fs::remove_file(main.join(".env")).unwrap();
    sb.git(&main, &["switch", "-q", "-c", "other"]);
    assert!(!wt.join(".env").exists());
}

#[test]
fn the_main_worktree_is_left_alone() {
    let sb = Sandbox::home();
    let main = repo(&sb);
    install(&sb, &main);
    let out = std::process::Command::new(hook_path(&sb, &main))
        .current_dir(&main)
        .args(["0000000000000000000000000000000000000000", "HEAD", "1"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
}

#[test]
fn an_existing_hook_runs_after_include_with_its_arguments_and_status() {
    let sb = Sandbox::home();
    let main = repo(&sb);
    let log = sb.p("hook.log");
    user_hook(
        &sb,
        &main,
        &format!(
            "{{ echo \"$@\"; test -f .env && echo env-present; }} >> '{}'\nexit 7",
            log.display()
        ),
    );
    install(&sb, &main);

    let wt = sb.p("wt");
    let add = sb.git_raw(
        &main,
        &["worktree", "add", "-q", "--detach", &wt.to_string_lossy()],
    );
    assert!(!add.status.success());
    let sha = sb.git(&wt, &["rev-parse", "HEAD"]);
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        format!("{} {} 1\nenv-present\n", "0".repeat(40), sha.trim())
    );

    fs::write(&log, "").unwrap();
    let switch = sb.git_raw(&wt, &["switch", "-q", "-c", "topic"]);
    assert!(!switch.status.success());
    assert!(fs::read_to_string(&log)
        .unwrap()
        .starts_with(&format!("{0} {0} 1\n", sha.trim())));
}

#[test]
fn install_is_idempotent_and_uninstall_restores_the_original_byte_for_byte() {
    let sb = Sandbox::home();
    let main = repo(&sb);
    let (hook, original) = user_hook(&sb, &main, "echo original");
    let mode = hook.metadata().unwrap().permissions().mode();
    let mtime = hook.metadata().unwrap().modified().unwrap();

    install(&sb, &main);
    let installed = fs::read(&hook).unwrap();
    assert_ne!(installed, original);
    assert_eq!(hook.metadata().unwrap().permissions().mode() & 0o111, 0o111);
    let again = install(&sb, &main);
    assert!(again.contains("already installed"), "{again}");
    assert_eq!(fs::read(&hook).unwrap(), installed);

    let out = setup(&sb, &main, &["--uninstall"]);
    assert!(out.contains("restored"), "{out}");
    assert_eq!(fs::read(&hook).unwrap(), original);
    assert_eq!(hook.metadata().unwrap().permissions().mode(), mode);
    assert_eq!(hook.metadata().unwrap().modified().unwrap(), mtime);
    assert_eq!(
        fs::read_dir(hook.parent().unwrap())
            .unwrap()
            .filter(|e| e
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("sharetree"))
            .count(),
        0
    );

    let out = setup(&sb, &main, &["--uninstall"]);
    assert!(out.contains("not installed"), "{out}");
    assert_eq!(fs::read(&hook).unwrap(), original);
}

#[test]
fn uninstall_without_an_original_removes_the_hook() {
    let sb = Sandbox::home();
    let main = repo(&sb);
    let hook = hook_path(&sb, &main);
    install(&sb, &main);
    assert!(hook.exists());
    setup(&sb, &main, &["--uninstall"]);
    assert!(!hook.exists());
}

#[test]
fn a_hook_that_is_not_ours_survives_uninstall() {
    let sb = Sandbox::home();
    let main = repo(&sb);
    let (hook, original) = user_hook(&sb, &main, "echo mine");
    let out = setup(&sb, &main, &["--uninstall"]);
    assert!(out.contains("not installed"), "{out}");
    assert_eq!(fs::read(&hook).unwrap(), original);
}

#[test]
fn install_honors_core_hookspath() {
    let sb = Sandbox::home();
    let main = repo(&sb);
    let dir = sb.p("shared-hooks");
    sb.git(&main, &["config", "core.hooksPath", &dir.to_string_lossy()]);
    install(&sb, &main);
    assert!(dir.join("post-checkout").exists());
    assert!(!main.join(".git/hooks/post-checkout").exists());

    let wt = plain_add(&sb, &main, "wt");
    assert!(wt.join(".env").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn the_background_reshare_logs_its_output_in_the_worktrees_git_dir() {
    let sb = Sandbox::home();
    let main = repo(&sb);
    install(&sb, &main);
    let wt = plain_add(&sb, &main, "hooked");
    let git_dir = sb.git(&wt, &["rev-parse", "--absolute-git-dir"]);
    let log = PathBuf::from(git_dir.trim()).join("sharetree-reshare.log");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let text = fs::read_to_string(&log).unwrap_or_default();
        if text.contains("sharetree: shared ") {
            break;
        }
        assert!(Instant::now() < deadline, "reshare wrote no log");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn the_hook_does_nothing_for_a_run_that_sharetree_add_started() {
    let sb = Sandbox::home();
    let main = repo(&sb);
    let wt = plain_add(&sb, &main, "wt");
    install(&sb, &main);
    let run = |started_by_add: bool| {
        let mut cmd = std::process::Command::new(hook_path(&sb, &main));
        sb.env(&mut cmd);
        cmd.current_dir(&wt)
            .args(["0000000000000000000000000000000000000000", "HEAD", "1"]);
        if started_by_add {
            cmd.env("SHARETREE_IN_ADD", "1");
        }
        cmd.output().unwrap()
    };

    let out = run(true);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert!(!wt.join(".env").exists());

    assert!(run(false).status.success());
    assert!(wt.join(".env").exists());
}

#[test]
fn sharetree_add_does_not_trigger_the_installed_hook_a_second_time() {
    let Some(sb) = Sandbox::reflink() else { return };
    let main = repo(&sb);
    install(&sb, &main);
    let dest = sb.p("cow");
    let err = sb.sharetree_ok(&main, &["add", "--detach", &dest.to_string_lossy()]);
    let placed = fs::read(dest.join(".env")).unwrap();
    assert_eq!(placed, b"SECRET=1\n", "{err}");
    assert!(!err.contains("destination already exists"), "{err}");
    assert!(!err.contains("sharetree: shared "), "{err}");
}

#[test]
fn a_worktree_made_by_plain_git_is_reshared() {
    let Some(sb) = Sandbox::reflink() else { return };
    let main = sb.repo("main", &[]);
    for i in 0..4u64 {
        write(
            &main.join(format!("assets/blob{i}.bin")),
            &bytes(500 + i, 256 * 1024),
        );
    }
    sb.commit_all(&main, "assets");
    let candidates = |wt: &Path| -> String {
        sb.sharetree_ok(
            wt,
            &["reshare", "--dry-run", "--from", &main.to_string_lossy()],
        )
    };
    let control = plain_add(&sb, &main, "control");
    assert!(!candidates(&control).contains("found 0 candidate"));

    install(&sb, &main);
    let wt = plain_add(&sb, &main, "hooked");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !candidates(&wt).contains("found 0 candidate") {
        assert!(Instant::now() < deadline, "reshare never ran");
        std::thread::sleep(Duration::from_millis(100));
    }
}
