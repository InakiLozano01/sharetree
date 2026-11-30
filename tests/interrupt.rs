#![cfg(unix)]

mod common;

use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Stdio};
use std::time::{Duration, Instant};

use common::*;

const SIGNALS: [i32; 5] = [
    libc::SIGINT,
    libc::SIGTERM,
    libc::SIGHUP,
    libc::SIGQUIT,
    libc::SIGPIPE,
];

struct Run {
    child: Child,
    stderr: BufReader<ChildStderr>,
}

impl Run {
    fn start(sb: &Sandbox, main: &Path, pause: Option<&str>, args: &[&str]) -> Run {
        let mut cmd = sb.sharetree_cmd(main);
        if let Some(phase) = pause {
            cmd.env("SHARETREE_TEST_PAUSE", phase);
        }
        Run::spawn(cmd, args)
    }

    fn spawn(mut cmd: Command, args: &[&str]) -> Run {
        let mut child = cmd
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let stderr = BufReader::new(child.stderr.take().unwrap());
        Run { child, stderr }
    }

    fn wait_for_pause(&mut self, phase: &str) {
        let marker = format!("paused at {phase}");
        let mut seen = String::new();
        loop {
            let mut line = String::new();
            if self.stderr.read_line(&mut line).unwrap() == 0 {
                panic!("sharetree exited before pausing at {phase}:\n{seen}");
            }
            if line.contains(&marker) {
                return;
            }
            seen.push_str(&line);
        }
    }

    fn signal(&self, sig: i32, group: bool) {
        let pid = self.child.id() as i32;
        let target = if group { -pid } else { pid };
        assert_eq!(
            unsafe { libc::kill(target, sig) },
            0,
            "kill({target}, {sig})"
        );
    }

    fn finish(mut self) -> Option<i32> {
        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "sharetree did not exit");
            std::thread::sleep(Duration::from_millis(10));
        };
        status.code()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        let _ = self.child.wait();
    }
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

fn assert_nothing_left(sb: &Sandbox, main: &Path, dest: &Path, context: &str) {
    assert!(!dest.exists(), "{context}: partial directory left");
    assert_eq!(registrations(sb, main), 1, "{context}: registration left");
    assert!(
        std::fs::read_dir(main.join(".git/worktrees")).map_or(true, |mut d| d.next().is_none()),
        "{context}: admin directory left"
    );
    assert!(!branch_exists(sb, main, "x"), "{context}: branch left");
}

fn interrupt_at(sb: &Sandbox, main: &Path, args: &[&str], phase: &str, sig: i32, group: bool) {
    let dest = sb.p("cow");
    let mut run = Run::start(sb, main, Some(phase), args);
    run.wait_for_pause(phase);
    run.signal(sig, group);
    let code = run.finish();
    let context = format!("signal {sig} at {phase}, group delivery {group}");
    assert_eq!(code, Some(128 + sig), "{context}");
    assert_nothing_left(sb, main, &dest, &context);
}

fn add_args(sb: &Sandbox, extra: &[&str]) -> Vec<String> {
    ["add", "-b", "x"]
        .into_iter()
        .chain(extra.iter().copied())
        .map(String::from)
        .chain([sb.p("cow").to_string_lossy().into_owned()])
        .collect()
}

fn sparse_add_args(sb: &Sandbox) -> Vec<String> {
    add_args(sb, &["--no-cow", "--sparse", "."])
}

fn as_strs(args: &[String]) -> Vec<&str> {
    args.iter().map(String::as_str).collect()
}

fn rollback_everywhere(sb: &Sandbox, args: &[String], phases: &[&str]) {
    let main = sb.repo("main", &[]);
    let args = as_strs(args);
    for phase in phases {
        for sig in SIGNALS {
            for group in [false, true] {
                interrupt_at(sb, &main, &args, phase, sig, group);
            }
        }
    }
    sb.sharetree_ok(&main, &args);
    assert!(branch_exists(sb, &main, "x"));
}

#[test]
fn every_signal_before_the_checkout_rolls_back_sparse_add() {
    let sb = Sandbox::home();
    rollback_everywhere(&sb, &sparse_add_args(&sb), &["registered", "checkout"]);
}

#[test]
fn every_signal_before_the_checkout_rolls_back_cow_add() {
    let Some(sb) = Sandbox::reflink() else { return };
    rollback_everywhere(
        &sb,
        &add_args(&sb, &[]),
        &["registered", "cloning", "checkout"],
    );
}

fn stall_registration(sb: &Sandbox) -> (String, PathBuf) {
    let real = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap()
        .stdout;
    let real = String::from_utf8(real).unwrap();
    let bin = sb.p("stall-bin");
    let marker = sb.p("registering");
    let wrapper = bin.join("git");
    write(
        &wrapper,
        format!(
            "#!/bin/sh\n\
             if [ \"$1 $2 $3\" = \"worktree add --no-checkout\" ]; then\n\
             '{real}' branch x HEAD\n\
             echo registering > '{marker}'\n\
             exec sleep 600\n\
             fi\n\
             exec '{real}' \"$@\"\n",
            real = real.trim(),
            marker = marker.display()
        )
        .as_bytes(),
    );
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    (path, marker)
}

fn interrupt_registration(sb: &Sandbox, args: &[String]) {
    let main = sb.repo("main", &[]);
    let (path, marker) = stall_registration(sb);
    let dest = sb.p("cow");
    let args = as_strs(args);
    for sig in SIGNALS {
        for group in [false, true] {
            let mut cmd = sb.sharetree_cmd(&main);
            cmd.env("PATH", &path);
            let run = Run::spawn(cmd, &args);
            wait_for_file(&marker);
            run.signal(sig, group);
            let code = run.finish();
            let context = format!("signal {sig} while git registers, group delivery {group}");
            assert_eq!(code, Some(128 + sig), "{context}");
            assert_nothing_left(sb, &main, &dest, &context);
            std::fs::remove_file(&marker).unwrap();
        }
    }
}

#[test]
fn a_signal_while_git_registers_a_sparse_add_deletes_the_branch_it_created() {
    let sb = Sandbox::home();
    interrupt_registration(&sb, &sparse_add_args(&sb));
}

#[test]
fn a_signal_while_git_registers_a_cow_add_deletes_the_branch_it_created() {
    let Some(sb) = Sandbox::reflink() else { return };
    interrupt_registration(&sb, &add_args(&sb, &[]));
}

fn wait_for_file(path: &Path) -> String {
    for _ in 0..3000 {
        if let Some(text) = std::fs::read_to_string(path)
            .ok()
            .filter(|t| t.ends_with('\n'))
        {
            return text;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{} never appeared", path.display());
}

fn pid_is_gone(pid: i32) -> bool {
    let alive = unsafe { libc::kill(pid, 0) } == 0;
    !alive && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

fn block_checkout(sb: &Sandbox, main: &Path) -> PathBuf {
    let marker = sb.p("smudge.pid");
    write(&main.join(".gitattributes"), b"big.bin filter=slow\n");
    sb.commit_all(main, "slow filter");
    sb.git(
        main,
        &[
            "config",
            "filter.slow.smudge",
            &format!(
                "echo $PPID > '{}'; exec sleep 600 2>/dev/null",
                marker.display()
            ),
        ],
    );
    marker
}

fn stop_running_checkout(sb: &Sandbox, args: &[String]) {
    let main = sb.repo("main", &[]);
    let marker = block_checkout(sb, &main);
    let dest = sb.p("cow");
    let args = as_strs(args);
    for (sig, group) in [
        (libc::SIGTERM, false),
        (libc::SIGINT, false),
        (libc::SIGHUP, true),
        (libc::SIGINT, true),
    ] {
        let run = Run::start(sb, &main, None, &args);
        let git_pid: i32 = wait_for_file(&marker).trim().parse().unwrap();
        run.signal(sig, group);
        let code = run.finish();
        let context = format!("signal {sig} during checkout, group delivery {group}");
        assert_eq!(code, Some(128 + sig), "{context}");
        assert!(pid_is_gone(git_pid), "{context}: git {git_pid} still alive");
        assert_nothing_left(sb, &main, &dest, &context);
        std::fs::remove_file(&marker).unwrap();
    }
}

#[test]
fn signals_stop_a_running_checkout_even_when_only_sharetree_is_signalled() {
    let sb = Sandbox::home();
    stop_running_checkout(&sb, &sparse_add_args(&sb));
}

#[test]
fn signals_stop_a_running_cow_checkout_even_when_only_sharetree_is_signalled() {
    let Some(sb) = Sandbox::reflink() else { return };
    stop_running_checkout(&sb, &add_args(&sb, &[]));
}

fn keep_worktree_after_checkout(sb: &Sandbox, args: &[String]) {
    let main = sb.repo("main", &[]);
    let started = sb.p("hook.started");
    let hook = main.join(".git/hooks/post-checkout");
    write(
        &hook,
        format!(
            "#!/bin/sh\necho started > '{}'\nexec sleep 600 >/dev/null 2>&1\n",
            started.display()
        )
        .as_bytes(),
    );
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let dest = sb.p("cow");
    let args = as_strs(args);
    for (sig, group) in [(libc::SIGTERM, false), (libc::SIGINT, true)] {
        let run = Run::start(sb, &main, None, &args);
        wait_for_file(&started);
        run.signal(sig, group);
        let code = run.finish();
        let context = format!("signal {sig} during the hook, group delivery {group}");
        assert_eq!(code, Some(128 + sig), "{context}");
        assert_eq!(registrations(sb, &main), 2, "{context}");
        assert!(branch_exists(sb, &main, "x"), "{context}");
        assert!(dest.join("big.bin").is_file(), "{context}");
        assert_eq!(sb.git(&dest, &["status", "--porcelain"]), "", "{context}");
        sb.git(
            &main,
            &["worktree", "remove", "--force", dest.to_str().unwrap()],
        );
        sb.git(&main, &["branch", "-D", "x"]);
        std::fs::remove_file(&started).unwrap();
    }
}

#[test]
fn signal_after_the_checkout_keeps_a_complete_sparse_worktree() {
    let sb = Sandbox::home();
    keep_worktree_after_checkout(&sb, &sparse_add_args(&sb));
}

#[test]
fn signal_after_the_checkout_keeps_a_complete_cow_worktree() {
    let Some(sb) = Sandbox::reflink() else { return };
    keep_worktree_after_checkout(&sb, &add_args(&sb, &[]));
}

#[test]
fn a_second_signal_exits_without_waiting_for_the_rollback() {
    let Some(sb) = Sandbox::reflink() else { return };
    let main = sb.repo("main", &[]);
    let args = add_args(&sb, &[]);
    let mut run = Run::start(&sb, &main, Some("registered"), &as_strs(&args));
    run.wait_for_pause("registered");
    let lock = std::fs::File::create(main.join(".git/sharetree-register.lock")).unwrap();
    lock.lock().unwrap();
    run.signal(libc::SIGTERM, false);
    run.signal(libc::SIGHUP, false);
    let code = run.finish().unwrap();
    assert!(
        [128 + libc::SIGTERM, 128 + libc::SIGHUP].contains(&code),
        "{code}"
    );
    assert_eq!(registrations(&sb, &main), 2);
}
