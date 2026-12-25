#![cfg(unix)]

mod common;

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use common::*;

fn kill_at(sb: &Sandbox, main: &Path, phase: &str, args: &[&str]) {
    let mut child = sb
        .sharetree_cmd(main)
        .env("SHARETREE_TEST_PAUSE", phase)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let marker = format!("paused at {phase}");
    let seen = BufReader::new(child.stderr.take().unwrap())
        .lines()
        .map(Result::unwrap)
        .find(|line| line.contains(&marker));
    assert!(seen.is_some(), "never reached {phase}");
    assert_eq!(
        unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) },
        0
    );
    child.wait().unwrap();
}

fn pending(main: &Path) -> usize {
    fs::read_dir(main.join(".git/sharetree-pending")).map_or(0, Iterator::count)
}

fn worktrees(sb: &Sandbox, main: &Path) -> usize {
    sb.git(main, &["worktree", "list"]).lines().count()
}

fn paths(sb: &Sandbox) -> (PathBuf, PathBuf, String) {
    let main = sb.repo("main", &[]);
    let wt = sb.p("wt");
    let arg = wt.to_string_lossy().into_owned();
    (main, wt, arg)
}

fn assert_same_command_succeeds(sb: &Sandbox, phases: &[&str], extra: &[&str]) {
    let (main, wt, arg) = paths(sb);
    for phase in phases {
        let mut args = vec!["add", "-b", "x"];
        args.extend(extra);
        args.push(&arg);
        kill_at(sb, &main, phase, &args);
        assert_eq!(worktrees(sb, &main), 2, "{phase}");
        assert_eq!(pending(&main), 1, "{phase}");

        let err = sb.sharetree_ok(&main, &args);
        assert!(
            err.contains("removed the unfinished worktree"),
            "{phase}: {err}"
        );
        assert_eq!(sb.git(&wt, &["status", "--porcelain"]), "", "{phase}");
        assert_eq!(
            sb.git(&wt, &["symbolic-ref", "--short", "HEAD"]).trim(),
            "x"
        );
        assert_eq!(pending(&main), 0, "{phase}");

        sb.sharetree_ok(&main, &["rm", "--sync", &arg]);
        sb.git(&main, &["branch", "-D", "x"]);
    }
}

#[test]
fn the_same_sparse_add_succeeds_after_a_kill() {
    let sb = Sandbox::home();
    assert_same_command_succeeds(&sb, &["registered", "checkout"], &["--sparse", "src"]);
}

#[test]
fn the_same_cow_add_succeeds_after_a_kill() {
    let Some(sb) = Sandbox::reflink() else { return };
    assert_same_command_succeeds(&sb, &["registered", "cloning", "checkout"], &[]);
}

#[test]
fn the_same_plain_git_add_succeeds_after_a_kill() {
    let sb = Sandbox::home();
    let (main, wt, arg) = paths(&sb);
    let started = sb.p("started");
    write(&main.join(".gitattributes"), b"small.txt filter=slow\n");
    sb.commit_all(&main, "attributes");
    let slow = format!("touch '{}'; sleep 60; cat", started.display());
    sb.git(&main, &["config", "filter.slow.smudge", &slow]);

    let args = ["add", "--no-cow", "-b", "x", arg.as_str()];
    let mut child = sb
        .sharetree_cmd(&main)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !started.exists() {
        assert!(Instant::now() < deadline, "the checkout never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    child.wait().unwrap();
    assert_eq!(worktrees(&sb, &main), 2);

    sb.git(&main, &["config", "filter.slow.smudge", "cat"]);
    let err = sb.sharetree_ok(&main, &args);
    assert!(err.contains("removed the unfinished worktree"), "{err}");
    assert_eq!(sb.git(&wt, &["status", "--porcelain"]), "");
    assert_eq!(pending(&main), 0);
}

#[test]
fn a_leftover_that_holds_someones_work_is_kept() {
    let sb = Sandbox::home();
    let (main, wt, arg) = paths(&sb);
    let args = ["add", "--sparse", "src", "--detach", arg.as_str()];
    kill_at(&sb, &main, "checkout", &args);

    write(&wt.join("notes.txt"), b"mine");
    let out = sb.sharetree(&main, &args);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        err.contains("notes.txt") && err.contains("keeping it"),
        "{err}"
    );
    assert_eq!(fs::read(wt.join("notes.txt")).unwrap(), b"mine");

    fs::remove_file(wt.join("notes.txt")).unwrap();
    write(&wt.join("small.txt"), b"edited\n");
    assert!(!sb.sharetree(&main, &args).status.success());
    assert_eq!(fs::read(wt.join("small.txt")).unwrap(), b"edited\n");

    fs::remove_file(wt.join("small.txt")).unwrap();
    sb.git(&wt, &["commit", "-q", "--allow-empty", "-m", "mine"]);
    let own = sb.git(&wt, &["rev-parse", "HEAD"]);
    assert!(!sb.sharetree(&main, &args).status.success());
    assert_eq!(sb.git(&wt, &["rev-parse", "HEAD"]), own);

    sb.sharetree_ok(&main, &["rm", "-f", "-f", "--sync", &arg]);
    sb.sharetree_ok(&main, &args);
    assert_eq!(pending(&main), 0);
}

#[test]
fn a_leftover_that_was_finished_by_hand_is_kept() {
    let sb = Sandbox::home();
    let (main, wt, arg) = paths(&sb);
    let args = ["add", "--sparse", ".", "--detach", arg.as_str()];
    kill_at(&sb, &main, "checkout", &args);
    sb.git(&wt, &["sparse-checkout", "disable"]);
    sb.git(&wt, &["reset", "-q", "--hard"]);

    assert!(!sb.sharetree(&main, &args).status.success());
    assert!(wt.join("big.bin").is_file());
    assert_eq!(worktrees(&sb, &main), 2);
}

#[test]
fn a_partly_written_file_does_not_block_the_retry() {
    let sb = Sandbox::home();
    let (main, wt, arg) = paths(&sb);
    let args = ["add", "--sparse", "src", "--detach", arg.as_str()];
    kill_at(&sb, &main, "checkout", &args);
    let whole = fs::read(main.join("big.bin")).unwrap();
    write(&wt.join("big.bin"), &whole[..1000]);

    sb.sharetree_ok(&main, &args);
    assert_eq!(fs::read(wt.join("big.bin")).unwrap(), whole);
}

#[test]
fn a_branch_taken_by_another_worktree_survives_the_retry() {
    let sb = Sandbox::home();
    let (main, _, arg) = paths(&sb);
    let args = ["add", "--sparse", "src", "-b", "x", arg.as_str()];
    kill_at(&sb, &main, "registered", &args);
    sb.sharetree_ok(&main, &["rm", "-f", "-f", "--sync", &arg]);
    let other = sb.p("other");
    sb.git(
        &main,
        &["worktree", "add", "-q", &other.to_string_lossy(), "x"],
    );

    assert!(!sb.sharetree(&main, &args).status.success());
    sb.git(&main, &["rev-parse", "--verify", "refs/heads/x"]);
    assert_eq!(sb.git(&other, &["status", "--porcelain"]), "");
}
