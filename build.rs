use std::path::Path;
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    out.status.success().then(|| text.trim().to_owned())
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().ok();
    let top =
        git(&["rev-parse", "--show-toplevel"]).and_then(|top| Path::new(&top).canonicalize().ok());
    let mut version = env!("CARGO_PKG_VERSION").to_owned();
    if source.is_some() && source == top {
        for name in ["HEAD", "logs/HEAD"] {
            if let Some(path) = git(&["rev-parse", "--git-path", name]) {
                if Path::new(&path).exists() {
                    println!("cargo:rerun-if-changed={path}");
                }
            }
        }
        if let Some(revision) = git(&["rev-parse", "--short=12", "HEAD"]) {
            version.push_str(&format!(" ({revision})"));
        }
    }
    println!("cargo:rustc-env=SHARETREE_VERSION={version}");
}
