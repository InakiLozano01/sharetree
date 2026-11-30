#![cfg(windows)]

use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::core::BOOL;
use windows_sys::Win32::System::Console::{
    AttachConsole, FreeConsole, GenerateConsoleCtrlEvent, SetConsoleCtrlHandler, CTRL_BREAK_EVENT,
    CTRL_C_EVENT,
};
use windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE;

const SENDER_ENV: &str = "SHARETREE_TEST_SEND_CTRL";
const EVENTS: [(u32, i32); 2] = [(CTRL_C_EVENT, 128 + 2), (CTRL_BREAK_EVENT, 128 + 21)];

unsafe extern "system" fn ignore(_: u32) -> BOOL {
    1
}

#[test]
fn console_event_sender() {
    let Ok(arg) = std::env::var(SENDER_ENV) else {
        return;
    };
    let (pid, event) = arg.split_once(':').unwrap();
    let (pid, event): (u32, u32) = (pid.parse().unwrap(), event.parse().unwrap());
    unsafe {
        FreeConsole();
        assert_ne!(
            AttachConsole(pid),
            0,
            "AttachConsole({pid}): {}",
            io::Error::last_os_error()
        );
        assert_ne!(SetConsoleCtrlHandler(Some(ignore), 1), 0);
        assert_ne!(
            GenerateConsoleCtrlEvent(event, 0),
            0,
            "GenerateConsoleCtrlEvent({event}): {}",
            io::Error::last_os_error()
        );
    }
    std::thread::sleep(Duration::from_millis(500));
}

struct World {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
}

impl World {
    fn new() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let repo = root.join("repo");
        let world = World {
            _tmp: tmp,
            root,
            repo,
        };
        world.check(&world.root, "git", &["init", "-q", "repo"]);
        fs::write(world.repo.join(".git/info/attributes"), b"data.bin -text\n").unwrap();
        fs::write(world.repo.join("data.bin"), vec![42; 64 * 1024]).unwrap();
        world.git(&["add", "data.bin"]);
        world.git(&[
            "-c",
            "user.name=Sharetree Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "-qm",
            "initial",
        ]);
        world
    }

    fn command(&self, dir: &Path, program: impl AsRef<OsStr>) -> Command {
        let mut cmd = Command::new(program);
        cmd.current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.root.join("global.gitconfig"))
            .env("SHARETREE_CONFIG", self.root.join("sharetree.toml"))
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("SHARETREE_FORCE_FALLBACK")
            .env_remove("SHARETREE_TEST_PAUSE");
        cmd
    }

    fn check(&self, dir: &Path, program: &str, args: &[&str]) -> String {
        let out = self.command(dir, program).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "{program} {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn git(&self, args: &[&str]) -> String {
        self.check(&self.repo, "git", args)
    }

    fn dest(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn add_args(&self, branch: &str, name: &str) -> Vec<String> {
        [
            "add",
            "-b",
            branch,
            "--no-cow",
            "--sparse",
            ".",
            self.dest(name).to_str().unwrap(),
        ]
        .map(String::from)
        .into()
    }

    fn start(&self, branch: &str, name: &str, pause: Option<&str>) -> Run {
        let mut cmd = self.command(&self.repo, env!("CARGO_BIN_EXE_sharetree"));
        if let Some(phase) = pause {
            cmd.env("SHARETREE_TEST_PAUSE", phase);
        }
        let mut child = cmd
            .args(self.add_args(branch, name))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NEW_CONSOLE)
            .spawn()
            .unwrap();
        let stderr = BufReader::new(child.stderr.take().unwrap());
        Run { child, stderr }
    }

    fn branch_exists(&self, branch: &str) -> bool {
        self.command(&self.repo, "git")
            .args(["rev-parse", "--verify", &format!("refs/heads/{branch}")])
            .output()
            .unwrap()
            .status
            .success()
    }

    fn assert_nothing_left(&self, branch: &str, name: &str, context: &str) {
        assert!(
            !self.dest(name).exists(),
            "{context}: partial directory left"
        );
        let list = self.git(&["worktree", "list", "--porcelain"]);
        assert_eq!(
            list.matches("worktree ").count(),
            1,
            "{context}: registration left\n{list}"
        );
        assert!(
            fs::read_dir(self.repo.join(".git/worktrees")).map_or(true, |mut d| d.next().is_none()),
            "{context}: admin directory left"
        );
        assert!(
            !self.branch_exists(branch),
            "{context}: branch {branch} left"
        );
    }
}

struct Run {
    child: Child,
    stderr: BufReader<ChildStderr>,
}

impl Run {
    fn wait_for(&mut self, marker: &str) {
        let mut seen = String::new();
        loop {
            let mut line = String::new();
            if self.stderr.read_line(&mut line).unwrap() == 0 {
                panic!("sharetree exited before printing {marker:?}:\n{seen}");
            }
            if line.contains(marker) {
                return;
            }
            seen.push_str(&line);
        }
    }

    fn send(&self, event: u32) {
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "console_event_sender", "--nocapture"])
            .env(SENDER_ENV, format!("{}:{event}", self.child.id()))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "sending console event {event}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn finish(mut self) -> Option<i32> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            assert!(Instant::now() < deadline, "sharetree did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn rollback_at(phase: &str) {
    let world = World::new();
    for (event, code) in EVENTS {
        let mut run = world.start("x", "cow", Some(phase));
        run.wait_for(&format!("paused at {phase}"));
        run.send(event);
        let context = format!("console event {event} at {phase}");
        assert_eq!(run.finish(), Some(code), "{context}");
        world.assert_nothing_left("x", "cow", &context);
    }
    let out = world
        .command(&world.repo, env!("CARGO_BIN_EXE_sharetree"))
        .args(world.add_args("x", "cow"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "rerun after rollback: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(world.branch_exists("x"));
    assert!(world.dest("cow").join("data.bin").is_file());
}

#[test]
fn console_events_after_registration_roll_back_the_worktree_and_branch() {
    rollback_at("registered");
}

#[test]
fn console_events_before_the_checkout_roll_back_the_worktree_and_branch() {
    rollback_at("checkout");
}

#[test]
fn console_events_after_the_checkout_keep_the_complete_worktree() {
    let world = World::new();
    let hook = world.repo.join(".git/hooks/post-checkout");
    fs::write(
        &hook,
        "#!/bin/sh\necho hook-started >&2\nexec sleep 120 >/dev/null 2>&1\n",
    )
    .unwrap();
    for (event, code) in EVENTS {
        let branch = format!("keep-{event}");
        let name = format!("cow-{event}");
        let mut run = world.start(&branch, &name, None);
        run.wait_for("hook-started");
        run.send(event);
        let context = format!("console event {event} during the hook");
        assert_eq!(run.finish(), Some(code), "{context}");
        assert!(world.branch_exists(&branch), "{context}: branch lost");
        let list = world.git(&["worktree", "list", "--porcelain"]);
        assert!(
            list.contains(&format!("branch refs/heads/{branch}")),
            "{context}: registration lost\n{list}"
        );
        let dest = world.dest(&name);
        assert!(dest.join("data.bin").is_file(), "{context}");
        assert_eq!(
            world.check(&dest, "git", &["status", "--porcelain"]),
            "",
            "{context}"
        );
    }
}
