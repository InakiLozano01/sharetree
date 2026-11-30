#![cfg(unix)]

mod common;

use std::path::Path;

use common::*;

fn stock_sparse(sb: &Sandbox, main: &Path, name: &str, dirs: &[&str]) {
    let dest = sb.p(name);
    sb.git(
        main,
        &[
            "worktree",
            "add",
            "-q",
            "--no-checkout",
            "--detach",
            &dest.to_string_lossy(),
        ],
    );
    let mut set = vec!["sparse-checkout", "set", "--cone", "--"];
    set.extend_from_slice(dirs);
    sb.git(&dest, &set);
    sb.git(&dest, &["reset", "-q", "--hard"]);
}

#[test]
fn sparse_worktree_shares_blocks_and_matches_stock_git() {
    let Some(sb) = Sandbox::reflink() else { return };
    let main = sb.repo("main", &[]);
    stock_sparse(&sb, &main, "stock", &["src/mod2", "bin"]);
    let err = sb.sharetree_ok(
        &main,
        &[
            "add",
            "--detach",
            "--sparse",
            "src/mod2",
            "--sparse=bin",
            &sb.p("cow").to_string_lossy(),
        ],
    );
    assert_equivalent(&sb, &sb.p("stock"), &sb.p("cow"));
    assert!(!sb.p("cow/src/mod3").exists());
    assert!(!sb.p("cow/docs").exists());
    assert!(sb.p("cow/src/mod2/data2.bin").exists());
    assert!(!err.contains("running plain"), "{err}");
    assert_eq!(reflinked(&err), 3, "{err}");
}

#[test]
fn sparse_worktree_is_sparse_without_reflinks() {
    let sb = Sandbox::home();
    let main = sb.repo("main", &[]);
    stock_sparse(&sb, &main, "stock", &["src/mod2"]);
    let err = sb.sharetree_ok(
        &main,
        &[
            "add",
            "--no-cow",
            "--detach",
            "--sparse",
            "src/mod2",
            &sb.p("cow").to_string_lossy(),
        ],
    );
    assert_equivalent(&sb, &sb.p("stock"), &sb.p("cow"));
    assert!(!sb.p("cow/src/mod3").exists(), "{err}");
}

#[test]
fn sparse_worktree_runs_post_checkout_once_the_cone_is_in_place() {
    let sb = Sandbox::home();
    let main = sb.repo("main", &[]);
    write(
        &main.join(".git/hooks/post-checkout"),
        b"#!/bin/sh\nls src > hook-saw\n",
    );
    std::fs::set_permissions(
        main.join(".git/hooks/post-checkout"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    sb.sharetree_ok(
        &main,
        &[
            "add",
            "--no-cow",
            "--detach",
            "--sparse",
            "src/mod2",
            &sb.p("cow").to_string_lossy(),
        ],
    );
    assert_eq!(
        std::fs::read_to_string(sb.p("cow/hook-saw")).unwrap(),
        "mod2\n"
    );
}

#[test]
fn sparse_without_a_directory_is_an_error() {
    let sb = Sandbox::home();
    let main = sb.repo("main", &[]);
    let out = sb.sharetree(&main, &["add", "--sparse"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--sparse requires a directory"));
}

#[test]
fn failed_sparse_setup_leaves_nothing_behind() {
    // a glob is not a cone-mode directory, so git refuses it after registration
    let mut fixtures = vec![(Sandbox::home(), "--no-cow")];
    fixtures.extend(Sandbox::reflink().map(|sb| (sb, "--quiet")));
    for (sb, mode) in fixtures {
        let main = sb.repo("main", &[]);
        let out = sb.sharetree(
            &main,
            &[
                "add",
                mode,
                "--detach",
                "--sparse",
                "src/mod*",
                &sb.p("cow").to_string_lossy(),
            ],
        );
        assert!(!out.status.success(), "{mode}");
        assert!(!sb.p("cow").exists(), "{mode}");
        assert_eq!(sb.git(&main, &["worktree", "list"]).lines().count(), 1);
    }
}
