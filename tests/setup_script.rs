#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use common::*;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const PLACEHOLDER: &str = "/ABSOLUTE/PATH/TO/sharetree";

#[derive(Clone, Copy)]
enum Cwd {
    Worktree,
    Repository,
}

struct Snippet {
    agent: &'static str,
    argv: Vec<String>,
    env: Option<&'static str>,
    substitute: Option<&'static str>,
    cwd: Cwd,
}

fn read(rel: &str) -> String {
    fs::read_to_string(Path::new(ROOT).join("integrations").join(rel)).unwrap()
}

fn json(rel: &str) -> serde_json::Value {
    serde_json::from_str(&read(rel)).unwrap_or_else(|err| panic!("{rel} is not valid JSON: {err}"))
}

fn toml(rel: &str) -> toml::Table {
    read(rel)
        .parse()
        .unwrap_or_else(|err| panic!("{rel} is not valid TOML: {err}"))
}

fn shell(agent: &'static str, command: &str, env: Option<&'static str>, cwd: Cwd) -> Snippet {
    Snippet {
        agent,
        argv: vec!["sh".into(), "-c".into(), command.into()],
        env,
        substitute: None,
        cwd,
    }
}

fn readme_command(agent: &'static str, env: Option<&'static str>, cwd: Cwd) -> Snippet {
    let readme = read(&format!("{agent}/README.md"));
    let block = readme
        .split("```sh\n")
        .nth(1)
        .unwrap_or_else(|| panic!("{agent} README has no sh block"));
    shell(agent, block.split("```").next().unwrap().trim(), env, cwd)
}

fn first_string(value: &serde_json::Value) -> &str {
    value[0].as_str().unwrap()
}

fn snippets() -> Vec<Snippet> {
    let cursor = json("cursor/worktrees.json");
    let paradev = json("paradev/config.json");
    let windsurf = json("windsurf/hooks.json");
    let zed = json("zed/tasks.json");
    let codex = toml("codex/environment.toml");
    let task = &zed[0];
    assert_eq!(task["hooks"][0], "create_worktree");
    let mut args: Vec<String> = vec![task["command"].as_str().unwrap().into()];
    args.extend(
        task["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string()),
    );
    let codex_script = codex["setup"]["script"].as_str().unwrap();
    vec![
        shell(
            "cursor",
            first_string(&cursor["setup-worktree-unix"]),
            None,
            Cwd::Worktree,
        ),
        shell(
            "paradev",
            first_string(&paradev["setup"]),
            Some("PARADEV_WORKSPACE_PATH"),
            Cwd::Repository,
        ),
        shell(
            "windsurf",
            windsurf["hooks"]["post_setup_worktree"][0]["command"]
                .as_str()
                .unwrap(),
            None,
            Cwd::Worktree,
        ),
        Snippet {
            agent: "zed",
            argv: args,
            env: None,
            substitute: Some("$ZED_WORKTREE_ROOT"),
            cwd: Cwd::Repository,
        },
        shell(
            "codex",
            codex_script,
            Some("CODEX_WORKTREE_PATH"),
            Cwd::Repository,
        ),
        shell("codex", codex_script, None, Cwd::Worktree),
        readme_command(
            "conductor",
            Some("CONDUCTOR_WORKSPACE_PATH"),
            Cwd::Repository,
        ),
        readme_command("sculptor", None, Cwd::Worktree),
        readme_command("vibe-kanban", None, Cwd::Worktree),
    ]
}

fn run(sb: &Sandbox, snippet: &Snippet, repo: &Path, worktree: &Path) -> Output {
    let bin = sb.p("bin");
    fs::create_dir_all(&bin).unwrap();
    if !bin.join("sharetree").exists() {
        symlink(BIN, bin.join("sharetree")).unwrap();
    }
    let argv: Vec<String> = snippet
        .argv
        .iter()
        .map(|arg| {
            let arg = arg.replace(PLACEHOLDER, ROOT);
            match snippet.substitute {
                Some(name) => arg.replace(name, worktree.to_str().unwrap()),
                None => arg,
            }
        })
        .collect();
    let mut cmd = Command::new(&argv[0]);
    sb.env(&mut cmd);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    cmd.args(&argv[1..])
        .current_dir(match snippet.cwd {
            Cwd::Worktree => worktree,
            Cwd::Repository => repo,
        })
        .env("PATH", path)
        .env("SHARETREE_NO_PROMPT", "1")
        .env("GIT_CEILING_DIRECTORIES", sb.root())
        .stdin(Stdio::null());
    if let Some(name) = snippet.env {
        cmd.env(name, worktree);
    }
    cmd.output().unwrap()
}

fn included_repo(sb: &Sandbox) -> (PathBuf, PathBuf) {
    let main = sb.repo("main", &[]);
    write(&main.join(".gitignore"), b".env\n");
    write(&main.join(".worktreeinclude"), b".env\n");
    sb.commit_all(&main, "include list");
    write(&main.join(".env"), b"SECRET=1\n");
    let worktree = sb.p("task");
    sb.git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "task",
            worktree.to_str().unwrap(),
        ],
    );
    (main, worktree)
}

fn reshare_output(sb: &Sandbox, worktree: &Path, stderr: &str) -> String {
    if cfg!(target_os = "macos") {
        return stderr.to_owned();
    }
    let git_dir = sb.git(worktree, &["rev-parse", "--absolute-git-dir"]);
    let log = PathBuf::from(git_dir.trim()).join("sharetree-reshare.log");
    for _ in 0..3000 {
        let text = fs::read_to_string(&log).unwrap_or_default();
        if text.contains("sharetree: shared ") {
            return text;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{} never got the reshare output", log.display());
}

#[test]
fn every_snippet_is_valid_and_includes_then_reshares_the_new_worktree() {
    for snippet in snippets() {
        let sb = Sandbox::home();
        let (main, worktree) = included_repo(&sb);
        assert!(!worktree.join(".env").exists());

        let out = run(&sb, &snippet, &main, &worktree);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{}: {stderr}", snippet.agent);
        assert_eq!(
            fs::read(worktree.join(".env")).unwrap(),
            b"SECRET=1\n",
            "{}: {stderr}",
            snippet.agent
        );
        let included = stderr.find("sharetree: include:");
        assert!(included.is_some(), "{}: {stderr}", snippet.agent);
        let reshared = reshare_output(&sb, &worktree, &stderr);
        assert!(
            reshared.contains("sharetree: shared "),
            "{}: {reshared}",
            snippet.agent
        );
        if cfg!(target_os = "macos") {
            assert!(
                stderr.find("sharetree: shared ") > included,
                "{}: {stderr}",
                snippet.agent
            );
        }
    }
}

#[test]
fn the_script_skips_the_main_worktree() {
    let sb = Sandbox::home();
    let (main, _) = included_repo(&sb);
    let snippet = readme_command("sculptor", None, Cwd::Repository);

    let out = run(&sb, &snippet, &main, &main);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(stderr.contains("not a linked worktree"), "{stderr}");
    assert!(!stderr.contains("sharetree: include:"), "{stderr}");
}
