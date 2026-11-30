#![cfg(unix)]

mod common;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use common::{reflinked, write, Sandbox, BIN};

fn script(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("integrations/claude-code")
        .join(name)
}

fn run(sb: &Sandbox, name: &str, dir: &Path, stdin: &str) -> Output {
    let bin = sb.p("bin");
    fs::create_dir_all(&bin).unwrap();
    let link = bin.join("sharetree");
    if !link.exists() {
        std::os::unix::fs::symlink(BIN, &link).unwrap();
    }
    let mut cmd = Command::new("sh");
    for (key, value) in sb.sharetree_cmd(dir).get_envs() {
        match value {
            Some(value) => cmd.env(key, value),
            None => cmd.env_remove(key),
        };
    }
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let mut child = cmd
        .arg(script(name))
        .current_dir(dir)
        .env("PATH", path)
        .env("SHARETREE_NO_PROMPT", "1")
        .env("GIT_CEILING_DIRECTORIES", sb.root())
        .env_remove("CLAUDE_PROJECT_DIR")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env("SHARETREE_CLAUDE_MANAGED_SETTINGS", sb.p("managed.json"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn create(sb: &Sandbox, repo: &Path, name: &str) -> Output {
    let json = json_object(&[
        ("session_id", "s1"),
        ("cwd", &repo.to_string_lossy()),
        ("name", name),
    ]);
    run(sb, "worktree-create.sh", repo, &json)
}

fn remove(sb: &Sandbox, repo: &Path, path: &Path) -> Output {
    let json = json_object(&[("worktree_path", &path.to_string_lossy())]);
    run(sb, "worktree-remove.sh", repo, &json)
}

fn json_object(fields: &[(&str, &str)]) -> String {
    let body: Vec<String> = fields
        .iter()
        .map(|(k, v)| {
            format!(
                "\"{k}\":\"{}\"",
                v.replace('\\', "\\\\").replace('"', "\\\"")
            )
        })
        .collect();
    format!("{{{}}}", body.join(","))
}

fn adapter_repo(sb: &Sandbox) -> PathBuf {
    let repo = sb.repo("main", &[]);
    write(&repo.join(".gitignore"), b".env\n.claude/worktrees/\n");
    write(&repo.join(".worktreeinclude"), b".env\n");
    sb.commit_all(&repo, "include list");
    write(&repo.join(".env"), b"TOKEN=1\n");
    fs::canonicalize(repo).unwrap()
}

fn expected_path(repo: &Path, name: &str) -> PathBuf {
    repo.join(".claude/worktrees").join(name)
}

fn branches(sb: &Sandbox, repo: &Path) -> Vec<String> {
    sb.git(repo, &["branch", "--format=%(refname:short)"])
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn create_makes_the_default_worktree_and_prints_only_its_path() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    let out = create(&sb, &repo, "task-a");
    assert!(out.status.success(), "{}", stderr(&out));
    let path = expected_path(&repo, "task-a");
    assert_eq!(stdout(&out), format!("{}\n", path.display()));
    assert_eq!(
        sb.git(&path, &["symbolic-ref", "--short", "HEAD"]).trim(),
        "worktree-task-a"
    );
    assert_eq!(
        sb.git(&path, &["rev-parse", "HEAD"]),
        sb.git(&repo, &["rev-parse", "HEAD"])
    );
    assert_eq!(fs::read(path.join(".env")).unwrap(), b"TOKEN=1\n");
    assert_eq!(sb.git(&path, &["status", "--porcelain"]), "");
}

#[test]
fn create_reopens_an_existing_worktree_of_the_same_name() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    assert!(create(&sb, &repo, "again").status.success());
    write(
        &expected_path(&repo, "again").join("scratch.txt"),
        b"keep\n",
    );
    let out = create(&sb, &repo, "again");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        stdout(&out),
        format!("{}\n", expected_path(&repo, "again").display())
    );
    assert!(expected_path(&repo, "again").join("scratch.txt").exists());
    assert_eq!(
        sb.git(&repo, &["worktree", "list", "--porcelain"])
            .matches("worktree ")
            .count(),
        2
    );
}

#[test]
fn create_reuses_a_branch_that_removal_kept() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    assert!(create(&sb, &repo, "resume").status.success());
    let path = expected_path(&repo, "resume");
    write(&path.join("work.txt"), b"work\n");
    sb.commit_all(&path, "work");
    assert!(remove(&sb, &repo, &path).status.success());
    let out = create(&sb, &repo, "resume");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(path.join("work.txt").exists());
}

#[test]
fn create_failures_exit_non_zero_with_the_reason_on_stderr_only() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    let outside = sb.p("not-a-repo");
    fs::create_dir_all(&outside).unwrap();
    let cases = [
        (create(&sb, &repo, "../escape"), "invalid worktree name"),
        (create(&sb, &repo, "bad name~"), "branch name"),
        (create(&sb, &outside, "x"), "no git work tree"),
        (
            run(&sb, "worktree-create.sh", &repo, "not json"),
            "not valid JSON",
        ),
        (run(&sb, "worktree-create.sh", &repo, "{}"), "no name"),
    ];
    for (out, reason) in cases {
        assert!(!out.status.success(), "{reason}");
        assert_eq!(stdout(&out), "", "{reason}");
        assert!(stderr(&out).contains(reason), "{reason}: {}", stderr(&out));
    }
}

#[test]
fn remove_deletes_a_clean_worktree_and_its_merged_branch() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    assert!(create(&sb, &repo, "clean").status.success());
    let path = expected_path(&repo, "clean");
    let out = remove(&sb, &repo, &path);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "");
    assert!(!path.exists());
    assert_eq!(branches(&sb, &repo), ["main"]);
}

#[test]
fn remove_refuses_a_dirty_worktree_and_says_how_to_force_it() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    assert!(create(&sb, &repo, "dirty").status.success());
    let path = expected_path(&repo, "dirty");
    write(&path.join("untracked.txt"), b"mine\n");
    let out = remove(&sb, &repo, &path);
    assert!(!out.status.success());
    assert_eq!(stdout(&out), "");
    let err = stderr(&out);
    assert!(
        err.contains(&format!("sharetree rm -f {}", path.display())),
        "{err}"
    );
    assert!(path.join("untracked.txt").exists());
    assert!(branches(&sb, &repo).contains(&"worktree-dirty".to_string()));
}

#[test]
fn remove_keeps_an_unmerged_branch_and_exits_zero() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    assert!(create(&sb, &repo, "ahead").status.success());
    let path = expected_path(&repo, "ahead");
    write(&path.join("work.txt"), b"work\n");
    sb.commit_all(&path, "work");
    let out = remove(&sb, &repo, &path);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(!path.exists());
    assert!(stderr(&out).contains("git branch -D worktree-ahead"));
    assert!(branches(&sb, &repo).contains(&"worktree-ahead".to_string()));
}

#[test]
fn remove_fails_for_a_path_that_is_not_a_worktree() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    let out = remove(&sb, &repo, &sb.p("nowhere"));
    assert!(!out.status.success());
    assert_eq!(stdout(&out), "");
    assert!(stderr(&out).contains("not a git worktree"));
    let out = run(&sb, "worktree-remove.sh", &repo, "{}");
    assert!(!out.status.success());
    assert!(stderr(&out).contains("no worktree_path"));
}

#[test]
fn cleanup_removes_what_it_can_and_reports_each_worktree() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    for name in ["gone", "ahead", "dirty"] {
        assert!(create(&sb, &repo, name).status.success());
    }
    let ahead = expected_path(&repo, "ahead");
    write(&ahead.join("work.txt"), b"work\n");
    sb.commit_all(&ahead, "work");
    let dirty = expected_path(&repo, "dirty");
    write(&dirty.join("untracked.txt"), b"mine\n");
    let elsewhere = sb.p("elsewhere");
    sb.git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "other",
            elsewhere.to_str().unwrap(),
        ],
    );

    let out = run(&sb, "worktree-cleanup.sh", &repo, "");
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let report = stdout(&out);
    let gone = expected_path(&repo, "gone");
    assert!(
        report.contains(&format!("removed {}\n", gone.display())),
        "{report}"
    );
    assert!(
        report.contains(&format!(
            "removed {}; kept branch worktree-ahead\n",
            ahead.display()
        )),
        "{report}"
    );
    assert!(
        report.contains(&format!("kept {}: ", dirty.display())),
        "{report}"
    );
    assert_eq!(report.lines().count(), 3, "{report}");
    assert!(!gone.exists() && !ahead.exists());
    assert!(dirty.exists() && elsewhere.exists());

    fs::remove_file(dirty.join("untracked.txt")).unwrap();
    let out = run(&sb, "worktree-cleanup.sh", &repo, "");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), format!("removed {}\n", dirty.display()));
}

fn scope_file(sb: &Sandbox, repo: &Path, scope: &str) -> PathBuf {
    match scope {
        "managed" => sb.p("managed.json"),
        "local" => repo.join(".claude/settings.local.json"),
        "project" => repo.join(".claude/settings.json"),
        "user" => sb.p("home/.claude/settings.json"),
        _ => unreachable!(),
    }
}

fn set_scope(sb: &Sandbox, repo: &Path, scope: &str, contents: &str) {
    write(&scope_file(sb, repo, scope), contents.as_bytes());
}

fn worktree_settings(body: &str) -> String {
    format!("{{\"worktree\":{{{body}}}}}")
}

fn untracked_dirs(repo: &Path, dirs: &[&str]) {
    for dir in dirs {
        write(&repo.join(dir).join("f.txt"), b"x\n");
    }
}

fn is_link_to(path: &Path, target: &Path) -> bool {
    fs::read_link(path).is_ok_and(|t| t == target)
}

#[test]
fn symlink_directories_link_ignored_directories_and_skip_with_a_notice() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    untracked_dirs(&repo, &["cache", "vendor-x/sub"]);
    set_scope(
        &sb,
        &repo,
        "project",
        &worktree_settings(
            r#""symlinkDirectories":["cache/","docs","vendor-x/sub","not-in-repo"]"#,
        ),
    );
    let out = create(&sb, &repo, "links");
    assert!(out.status.success(), "{}", stderr(&out));
    let path = expected_path(&repo, "links");
    assert_eq!(stdout(&out), format!("{}\n", path.display()));
    assert!(is_link_to(&path.join("cache"), &repo.join("cache")));
    assert!(path.join("docs").is_dir() && !path.join("docs").is_symlink());
    assert!(!path.join("vendor-x").exists());
    let err = stderr(&out);
    assert!(err.contains("skipped docs: destination exists"), "{err}");
    assert!(
        err.contains("skipped vendor-x/sub: parent directory is missing"),
        "{err}"
    );
    assert!(!path.join("not-in-repo").exists());
}

#[test]
fn settings_scopes_take_precedence_managed_local_project_user() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    let scopes = ["managed", "local", "project", "user"];
    untracked_dirs(&repo, &["d-managed", "d-local", "d-project", "d-user"]);
    for scope in scopes {
        set_scope(
            &sb,
            &repo,
            scope,
            &worktree_settings(&format!(r#""symlinkDirectories":["d-{scope}"]"#)),
        );
    }
    for scope in &scopes {
        let name = format!("by-{scope}");
        let out = create(&sb, &repo, &name);
        assert!(out.status.success(), "{}", stderr(&out));
        let path = expected_path(&repo, &name);
        for other in scopes {
            let linked = path.join(format!("d-{other}")).is_symlink();
            assert_eq!(linked, other == *scope, "{scope} vs {other}");
        }
        fs::remove_file(scope_file(&sb, &repo, scope)).unwrap();
    }
}

#[test]
fn a_scope_that_does_not_set_a_key_does_not_hide_a_lower_one() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    untracked_dirs(&repo, &["cache"]);
    set_scope(
        &sb,
        &repo,
        "local",
        &worktree_settings(r#""baseRef":"head""#),
    );
    set_scope(
        &sb,
        &repo,
        "user",
        &worktree_settings(r#""symlinkDirectories":["cache"]"#),
    );
    let out = create(&sb, &repo, "merged");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(expected_path(&repo, "merged").join("cache").is_symlink());
}

fn repo_with_origin_behind(sb: &Sandbox) -> (PathBuf, String, String) {
    let repo = adapter_repo(sb);
    let old = sb.git(&repo, &["rev-parse", "HEAD"]).trim().to_string();
    write(&repo.join("later.txt"), b"later\n");
    let new = sb.commit_all(&repo, "later");
    sb.git(&repo, &["update-ref", "refs/remotes/origin/main", &old]);
    (repo, old, new)
}

fn head_of(sb: &Sandbox, repo: &Path, name: &str) -> String {
    sb.git(&expected_path(repo, name), &["rev-parse", "HEAD"])
        .trim()
        .to_string()
}

#[test]
fn base_ref_fresh_uses_the_cached_origin_head_and_head_uses_head() {
    let sb = Sandbox::home();
    let (repo, old, new) = repo_with_origin_behind(&sb);
    sb.git(
        &repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );

    assert!(create(&sb, &repo, "default").status.success());
    assert_eq!(head_of(&sb, &repo, "default"), old);

    set_scope(
        &sb,
        &repo,
        "project",
        &worktree_settings(r#""baseRef":"fresh""#),
    );
    assert!(create(&sb, &repo, "fresh").status.success());
    assert_eq!(head_of(&sb, &repo, "fresh"), old);

    set_scope(
        &sb,
        &repo,
        "project",
        &worktree_settings(r#""baseRef":"head""#),
    );
    assert!(create(&sb, &repo, "head").status.success());
    assert_eq!(head_of(&sb, &repo, "head"), new);

    set_scope(
        &sb,
        &repo,
        "local",
        &worktree_settings(r#""baseRef":"fresh""#),
    );
    assert!(create(&sb, &repo, "local-wins").status.success());
    assert_eq!(head_of(&sb, &repo, "local-wins"), old);
}

#[test]
fn base_ref_fresh_falls_back_to_head_without_a_usable_origin_head() {
    let sb = Sandbox::home();
    let (repo, _, new) = repo_with_origin_behind(&sb);
    let out = create(&sb, &repo, "missing");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(head_of(&sb, &repo, "missing"), new);

    sb.git(
        &repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/gone",
        ],
    );
    let out = create(&sb, &repo, "dangling");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(head_of(&sb, &repo, "dangling"), new);
    assert_eq!(
        stdout(&out),
        format!("{}\n", expected_path(&repo, "dangling").display())
    );
}

#[test]
fn an_unknown_base_ref_warns_and_acts_as_fresh() {
    let sb = Sandbox::home();
    let (repo, old, _) = repo_with_origin_behind(&sb);
    sb.git(
        &repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    set_scope(
        &sb,
        &repo,
        "user",
        &worktree_settings(r#""baseRef":"yesterday""#),
    );
    let out = create(&sb, &repo, "unknown");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stderr(&out).contains("unknown worktree.baseRef 'yesterday'"));
    assert_eq!(head_of(&sb, &repo, "unknown"), old);
}

#[test]
fn sparse_paths_check_out_only_those_directories() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    set_scope(
        &sb,
        &repo,
        "project",
        &worktree_settings(r#""sparsePaths":["src/mod2","bin/"]"#),
    );
    let out = create(&sb, &repo, "sparse");
    assert!(out.status.success(), "{}", stderr(&out));
    let path = expected_path(&repo, "sparse");
    assert!(path.join("src/mod2/data2.bin").exists());
    assert!(path.join("bin/tool.sh").exists());
    assert!(!path.join("src/mod3").exists());
    assert!(!path.join("docs").exists());
    assert_eq!(
        sb.git(&path, &["sparse-checkout", "list"]).lines().count(),
        2
    );
}

#[test]
fn sparse_paths_worktree_reports_reflinked_files() {
    let Some(sb) = Sandbox::reflink() else { return };
    let repo = adapter_repo(&sb);
    set_scope(
        &sb,
        &repo,
        "local",
        &worktree_settings(r#""sparsePaths":["src/mod2","bin"]"#),
    );
    let out = create(&sb, &repo, "sparse-cow");
    assert!(out.status.success(), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(!err.contains("running plain"), "{err}");
    assert!(reflinked(&err) >= 2, "{err}");
    assert!(!expected_path(&repo, "sparse-cow").join("docs").exists());
}

#[test]
fn invalid_paths_and_settings_files_warn_without_failing() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    untracked_dirs(&repo, &["cache"]);
    set_scope(&sb, &repo, "managed", "[1,2]");
    set_scope(&sb, &repo, "local", "{ not json");
    set_scope(
        &sb,
        &repo,
        "project",
        &worktree_settings(
            r#""symlinkDirectories":["/etc","../out","a/./b","cache"],"sparsePaths":["/abs","x/../y"]"#,
        ),
    );
    let out = create(&sb, &repo, "invalid");
    assert!(out.status.success(), "{}", stderr(&out));
    let path = expected_path(&repo, "invalid");
    assert_eq!(stdout(&out), format!("{}\n", path.display()));
    let err = stderr(&out);
    for needle in [
        "managed.json: not a readable JSON object",
        "settings.local.json: not a readable JSON object",
        "worktree.symlinkDirectories entry '/etc'",
        "worktree.symlinkDirectories entry '../out'",
        "worktree.symlinkDirectories entry 'a/./b'",
        "worktree.sparsePaths entry '/abs'",
        "worktree.sparsePaths entry 'x/../y'",
    ] {
        assert!(err.contains(needle), "{needle}: {err}");
    }
    assert!(path.join("cache").is_symlink());
    assert!(path.join("docs/readme.md").exists());
}

#[test]
fn settings_of_the_wrong_type_are_ignored() {
    let sb = Sandbox::home();
    let repo = adapter_repo(&sb);
    set_scope(
        &sb,
        &repo,
        "project",
        r#"{"worktree":{"baseRef":5,"symlinkDirectories":"cache","sparsePaths":{"a":1}}}"#,
    );
    set_scope(&sb, &repo, "user", r#"{"worktree":"nope"}"#);
    let out = create(&sb, &repo, "types");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(expected_path(&repo, "types")
        .join("docs/readme.md")
        .exists());
}
