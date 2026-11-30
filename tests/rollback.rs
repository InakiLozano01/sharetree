#![cfg(unix)]

mod common;

use std::path::Path;

use common::*;

fn broken_checkout(sb: &Sandbox) -> (std::path::PathBuf, String) {
    let main = sb.repo("main", &[]);
    let first = sb.git(&main, &["rev-parse", "HEAD"]).trim().to_string();
    write(&main.join(".gitattributes"), b"big.bin filter=broken\n");
    sb.commit_all(&main, "require a filter");
    sb.git(&main, &["config", "filter.broken.smudge", "false"]);
    sb.git(&main, &["config", "filter.broken.required", "true"]);
    (main, first)
}

fn fix(sb: &Sandbox, main: &Path) {
    sb.git(main, &["config", "filter.broken.smudge", "cat"]);
}

fn branch_exists(sb: &Sandbox, main: &Path, name: &str) -> bool {
    sb.git_raw(
        main,
        &["rev-parse", "--verify", &format!("refs/heads/{name}")],
    )
    .status
    .success()
}

fn registrations(sb: &Sandbox, main: &Path) -> usize {
    sb.git(main, &["worktree", "list", "--porcelain"])
        .matches("worktree ")
        .count()
}

#[test]
fn failed_add_with_new_branch_leaves_nothing_and_can_be_retried() {
    let Some(sb) = Sandbox::reflink() else { return };
    let (main, _) = broken_checkout(&sb);
    let dest = sb.p("cow").to_string_lossy().into_owned();

    let failed = sb.sharetree(&main, &["add", "-b", "x", &dest]);
    assert!(!failed.status.success());
    assert!(!sb.p("cow").exists());
    assert_eq!(registrations(&sb, &main), 1);
    assert!(!branch_exists(&sb, &main, "x"));

    fix(&sb, &main);
    sb.sharetree_ok(&main, &["add", "-b", "x", &dest]);
    assert!(branch_exists(&sb, &main, "x"));
}

#[test]
fn attached_and_bundled_branch_options_are_cleaned_up() {
    let Some(sb) = Sandbox::reflink() else { return };
    let (main, _) = broken_checkout(&sb);
    for (i, args) in [vec!["-by"], vec!["-qb", "y"]].into_iter().enumerate() {
        let dest = sb.p(&format!("cow{i}")).to_string_lossy().into_owned();
        let mut full = vec!["add"];
        full.extend(args);
        full.push(&dest);
        assert!(!sb.sharetree(&main, &full).status.success());
        assert!(!branch_exists(&sb, &main, "y"), "{full:?}");
    }
}

#[test]
fn branch_that_moved_before_rollback_is_kept() {
    let Some(sb) = Sandbox::reflink() else { return };
    let (main, first) = broken_checkout(&sb);
    let git_dir = main.join(".git");
    sb.git(
        &main,
        &[
            "config",
            "filter.broken.smudge",
            &format!(
                "git --git-dir='{}' update-ref refs/heads/x {first}; false",
                git_dir.display()
            ),
        ],
    );
    let dest = sb.p("cow").to_string_lossy().into_owned();
    assert!(!sb
        .sharetree(&main, &["add", "-b", "x", &dest])
        .status
        .success());
    assert!(!sb.p("cow").exists());
    assert_eq!(registrations(&sb, &main), 1);
    assert_eq!(sb.git(&main, &["rev-parse", "refs/heads/x"]).trim(), first);
}

#[test]
fn reset_branch_with_capital_b_is_never_deleted() {
    let Some(sb) = Sandbox::reflink() else { return };
    let (main, first) = broken_checkout(&sb);
    sb.git(&main, &["branch", "keep", &first]);
    let dest = sb.p("cow").to_string_lossy().into_owned();
    assert!(!sb
        .sharetree(&main, &["add", "-B", "keep", &dest])
        .status
        .success());
    assert!(!sb.p("cow").exists());
    assert!(branch_exists(&sb, &main, "keep"));
}

#[test]
fn failed_sparse_add_with_new_branch_deletes_the_branch() {
    let sb = Sandbox::home();
    let (main, _) = broken_checkout(&sb);
    let dest = sb.p("cow").to_string_lossy().into_owned();

    let failed = sb.sharetree(
        &main,
        &["add", "--no-cow", "--sparse", ".", "-b", "x", &dest],
    );
    assert!(!failed.status.success());
    assert!(!sb.p("cow").exists());
    assert_eq!(registrations(&sb, &main), 1);
    assert!(!branch_exists(&sb, &main, "x"));
}
