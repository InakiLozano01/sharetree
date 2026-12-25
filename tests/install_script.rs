#![cfg(unix)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use common::*;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const TAG: &str = "v9.8.7";

fn on_path(name: &str) -> bool {
    Command::new(name).arg("--version").output().is_ok()
}

fn target() -> String {
    let arch = std::env::consts::ARCH;
    if cfg!(target_os = "macos") {
        format!("{arch}-apple-darwin")
    } else {
        format!("{arch}-unknown-linux-musl")
    }
}

fn sha256(path: &Path) -> String {
    let (program, args) = if on_path("sha256sum") {
        ("sha256sum", &[][..])
    } else {
        ("shasum", &["-a", "256"][..])
    };
    let out = Command::new(program).args(args).arg(path).output().unwrap();
    String::from_utf8(out.stdout).unwrap()[..64].to_owned()
}

fn release(sb: &Sandbox) -> PathBuf {
    let name = format!("sharetree-{TAG}-{}", target());
    let dir = sb.p("site/releases/download").join(TAG);
    let tree = sb.p("build").join(&name);
    fs::create_dir_all(&tree).unwrap();
    fs::create_dir_all(&dir).unwrap();
    fs::copy(BIN, tree.join("sharetree")).unwrap();
    fs::copy(
        env!("CARGO_BIN_EXE_git-sharetree"),
        tree.join("git-sharetree"),
    )
    .unwrap();
    let archive = dir.join(format!("{name}.tar.gz"));
    assert!(Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(sb.p("build"))
        .arg(&name)
        .status()
        .unwrap()
        .success());
    fs::write(
        dir.join(format!("{name}.tar.gz.sha256")),
        format!("{}  {name}.tar.gz\n", sha256(&archive)),
    )
    .unwrap();
    archive
}

fn install(sb: &Sandbox, args: &[&str]) -> Output {
    let mut cmd = Command::new("sh");
    sb.env(&mut cmd);
    cmd.arg(Path::new(ROOT).join("scripts/install.sh"))
        .args(args)
        .env(
            "SHARETREE_REPO_URL",
            format!("file://{}", sb.p("site").display()),
        )
        .env("SHARETREE_BIN_DIR", sb.p("bin"))
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn installs_and_upgrades_both_programs_without_questions() {
    if !on_path("curl") {
        eprintln!("SKIP: curl is not installed");
        return;
    }
    let sb = Sandbox::home();
    release(&sb);
    write(&sb.p("bin/sharetree"), b"an older version");
    for _ in 0..2 {
        let out = install(&sb, &[TAG]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{err}");
        assert!(err.contains("put") && err.contains("first"), "{err}");
    }
    for program in ["sharetree", "git-sharetree"] {
        let out = Command::new(sb.p("bin").join(program))
            .arg("--version")
            .output()
            .unwrap();
        assert!(out.status.success());
    }
    assert_eq!(fs::read_dir(sb.p("bin")).unwrap().count(), 2);
}

#[test]
fn a_wrong_checksum_or_tag_leaves_the_installed_version_in_place() {
    if !on_path("curl") {
        eprintln!("SKIP: curl is not installed");
        return;
    }
    let sb = Sandbox::home();
    let archive = release(&sb);
    write(&sb.p("bin/sharetree"), b"working");
    let mut bytes = fs::read(&archive).unwrap();
    bytes.push(0);
    fs::write(&archive, bytes).unwrap();
    for (tag, reason) in [
        (TAG, "checksum"),
        ("v0.0.1", "cannot download"),
        ("main", "not a release tag"),
    ] {
        let out = install(&sb, &[tag]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success());
        assert!(err.contains(reason), "{tag}: {err}");
        assert_eq!(fs::read(sb.p("bin/sharetree")).unwrap(), b"working");
        assert_eq!(fs::read_dir(sb.p("bin")).unwrap().count(), 1);
    }
}

#[test]
fn version_names_the_package_version() {
    let out = Command::new(BIN).arg("--version").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.starts_with(concat!("sharetree ", env!("CARGO_PKG_VERSION"))),
        "{text}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn aur_packages_take_their_version_and_checksums_from_the_release() {
    if !on_path("curl") || !on_path("bash") {
        eprintln!("SKIP: curl and bash are required");
        return;
    }
    let sb = Sandbox::home();
    let work = sb.p("work");
    fs::create_dir_all(work.join("scripts")).unwrap();
    fs::copy(
        Path::new(ROOT).join("scripts/update-aur.sh"),
        work.join("scripts/update-aur.sh"),
    )
    .unwrap();
    for package in ["sharetree", "sharetree-bin"] {
        for file in ["PKGBUILD", ".SRCINFO"] {
            let rel = Path::new("packaging/aur").join(package).join(file);
            write(
                &work.join(&rel),
                &fs::read(Path::new(ROOT).join(rel)).unwrap(),
            );
        }
    }
    let site = sb.p("site");
    for (arch, sum) in [("x86_64", "a"), ("aarch64", "b")] {
        write(
            &site.join(format!(
                "releases/download/{TAG}/sharetree-{TAG}-{arch}-unknown-linux-musl.tar.gz.sha256"
            )),
            format!("{}  archive\n", sum.repeat(64)).as_bytes(),
        );
    }
    let source = site.join(format!("archive/refs/tags/{TAG}.tar.gz"));
    write(&source, b"source");

    let out = Command::new("bash")
        .arg(work.join("scripts/update-aur.sh"))
        .arg(&TAG[1..])
        .env("SHARETREE_REPO_URL", format!("file://{}", site.display()))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let read = |rel: &str| fs::read_to_string(work.join("packaging/aur").join(rel)).unwrap();
    for file in ["PKGBUILD", ".SRCINFO"] {
        let binary = read(&format!("sharetree-bin/{file}"));
        assert!(binary.contains(&"a".repeat(64)) && binary.contains(&"b".repeat(64)));
        let from_source = read(&format!("sharetree/{file}"));
        assert!(from_source.contains(&sha256(&source)));
        for text in [binary, from_source] {
            assert!(text.contains(&TAG[1..]) && !text.contains(&"0".repeat(64)));
            assert!(!text.contains(env!("CARGO_PKG_VERSION")), "{text}");
        }
    }
}
