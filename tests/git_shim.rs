#![cfg(unix)]

mod common;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use common::*;

const SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/integrations/git-shim");

fn path_with(first: &[&Path]) -> OsString {
    let current = std::env::var_os("PATH").unwrap();
    std::env::join_paths(
        first
            .iter()
            .map(|p| p.to_path_buf())
            .chain(std::env::split_paths(&current)),
    )
    .unwrap()
}

fn shim(sb: &Sandbox, dir: &Path, args: &[&str]) -> Output {
    let bin = Path::new(env!("CARGO_BIN_EXE_git-sharetree"))
        .parent()
        .unwrap();
    let mut cmd = Command::new("git");
    cmd.current_dir(dir);
    sb.env(&mut cmd);
    cmd.env("PATH", path_with(&[Path::new(SHIM), bin]))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn ok(out: &Output) -> String {
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{err}");
    err
}

fn dest(sb: &Sandbox, name: &str) -> (PathBuf, String) {
    let path = sb.p(name);
    let text = path.to_string_lossy().into_owned();
    (path, text)
}

#[test]
fn worktree_add_reaches_sharetree_through_global_options() {
    let sb = Sandbox::home();
    let main = sb.repo("main", &[]);
    let repo = main.to_string_lossy().into_owned();
    for (name, globals) in [
        ("plain", vec!["-C", repo.as_str()]),
        (
            "split",
            vec!["-C", sb.root().to_str().unwrap(), "-C", "main"],
        ),
        (
            "config",
            vec!["-c", "checkout.workers=0", "--no-pager", "-C", &repo],
        ),
    ] {
        let (wt, path) = dest(&sb, name);
        let mut args = globals;
        args.extend(["worktree", "add", "-b", name, &path, "HEAD"]);
        let err = ok(&shim(&sb, sb.root(), &args));
        assert!(err.contains("sharetree: "), "{args:?}: {err}");
        assert!(!err.contains("--no-checkout"), "{args:?}: {err}");
        assert_eq!(sb.git(&wt, &["status", "--porcelain"]), "");
        assert_eq!(
            sb.git(&wt, &["symbolic-ref", "--short", "HEAD"]).trim(),
            name
        );
    }
}

#[test]
fn a_relative_destination_is_resolved_from_the_directory_c_names() {
    let sb = Sandbox::home();
    sb.repo("main", &[]);
    ok(&shim(
        &sb,
        sb.root(),
        &["-C", "main", "worktree", "add", "--detach", "../a b"],
    ));
    assert!(sb.p("a b/big.bin").is_file());
}

#[test]
fn command_line_configuration_reaches_the_checkout() {
    let sb = Sandbox::home();
    let main = sb.repo("main", &[]);
    write(&main.join(".gitattributes"), b"small.txt filter=loud\n");
    sb.commit_all(&main, "attributes");
    let (wt, path) = dest(&sb, "wt");
    ok(&shim(
        &sb,
        &main,
        &[
            "-c",
            "filter.loud.smudge=tr a-z A-Z",
            "worktree",
            "add",
            "--detach",
            &path,
        ],
    ));
    assert_eq!(std::fs::read(wt.join("small.txt")).unwrap(), b"TINY\n");
}

#[test]
fn git_dir_selects_the_repository_and_says_why_nothing_is_shared() {
    let sb = Sandbox::home();
    let main = sb.repo("main", &[]);
    let (wt, path) = dest(&sb, "wt");
    let git_dir = main.join(".git").to_string_lossy().into_owned();
    let err = ok(&shim(
        &sb,
        sb.root(),
        &["--git-dir", &git_dir, "worktree", "add", "--detach", &path],
    ));
    assert!(err.contains("GIT_DIR is set"), "{err}");
    assert!(wt.join("big.bin").is_file());
}

#[test]
fn every_other_command_is_plain_git() {
    let sb = Sandbox::home();
    let main = sb.repo("main", &[]);
    for args in [
        &["worktree", "list", "--porcelain"][..],
        &["log", "-1", "--format=%H  %s"],
        &["-C", "src", "rev-parse", "--show-prefix"],
        &["log", "--", "worktree", "add"],
        &["--version"],
        &["no-such-command"],
        &["worktree"],
        &["-C"],
    ] {
        let through = shim(&sb, &main, args);
        let stock = sb.git_raw(&main, args);
        assert_eq!(through.status.code(), stock.status.code(), "{args:?}");
        assert_eq!(through.stdout, stock.stdout, "{args:?}");
        assert_eq!(through.stderr, stock.stderr, "{args:?}");
    }
}

#[test]
fn a_failed_add_keeps_gits_exit_status_and_leaves_no_worktree() {
    let sb = Sandbox::home();
    let main = sb.repo("main", &[]);
    let (_, path) = dest(&sb, "wt");
    let args = ["worktree", "add", "--detach", &path, "no-such-ref"];
    let through = shim(&sb, &main, &args);
    assert_eq!(
        through.status.code(),
        sb.git_raw(&main, &args).status.code()
    );
    assert_eq!(sb.git(&main, &["worktree", "list"]).lines().count(), 1);
}

#[test]
fn a_wrapper_that_sends_git_back_to_sharetree_prints_no_false_fallback() {
    let Some(sb) = Sandbox::reflink() else { return };
    let main = sb.repo("main", &[]);
    let wrappers = sb.p("wrappers");
    let real = sb.git(&main, &["--exec-path"]).trim().to_string() + "/git";
    write(
        &wrappers.join("git"),
        format!(
            "#!/bin/sh\nif [ \"$1 $2\" = 'worktree add' ] && [ -z \"$NESTED\" ]; then\n shift 2\n NESTED=1 exec '{BIN}' add \"$@\"\nfi\nexec '{real}' \"$@\"\n"
        )
        .as_bytes(),
    );
    std::fs::set_permissions(
        wrappers.join("git"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let (_, path) = dest(&sb, "wt");
    let mut cmd = sb.sharetree_cmd(&main);
    let out = cmd
        .env("PATH", path_with(&[&wrappers]))
        .args(["add", "--detach", &path])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = ok(&out);
    assert!(reflinked(&err) > 0, "{err}");
    assert!(!err.contains("nothing to clone"), "{err}");
}
