use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};

use crate::backend::{self, Decision, Hint};
use crate::config::{Config, Volume};
#[cfg(unix)]
use crate::include;
use crate::pending::{self, Leftover, Pending, Record};
use crate::util::Trace;
use crate::{git, interrupt, rm, util, volume};

pub const DEFAULT_MIN_SIZE: u64 = 2049;

#[derive(Debug, Default, Clone)]
pub struct AddArgs {
    pub verbose: bool,
    pub quiet: bool,
    pub from: Option<PathBuf>,
    pub warm: bool,
    pub no_cow: bool,
    pub min_size: u64,
    pub forward: Vec<OsString>,
    pub git_args: Vec<OsString>,
    pub separator: bool,
    pub path: Option<OsString>,
    pub commitish: Option<OsString>,
    pub no_checkout: bool,
    pub orphan: bool,
    pub into_volume: bool,
    pub no_volume: bool,
    pub overlay: bool,
    pub windows_clone: bool,
    pub internal: bool,
    pub sparse: Vec<OsString>,
    pub requested: Option<PathBuf>,
}

impl AddArgs {
    pub fn locks(&self) -> bool {
        self.forward.iter().any(|arg| {
            arg.to_str()
                .is_some_and(|s| s.starts_with("--lo") && "--lock".starts_with(s))
        })
    }

    pub fn relocated(&self, path: &Path, lock_reason: Option<&str>) -> AddArgs {
        let mut a = self.clone();
        if let Some(r) = lock_reason {
            if !a.locks() {
                a.forward
                    .extend(["--lock".into(), "--reason".into(), OsString::from(r)]);
            }
        }
        a.path = Some(path.as_os_str().to_owned());
        a.git_args = a.forward.clone();
        if a.separator {
            a.git_args.push("--".into());
        }
        a.git_args.push(path.as_os_str().to_owned());
        if let Some(c) = &a.commitish {
            a.git_args.push(c.clone());
        }
        a
    }
}

fn parse_size(v: Option<&OsString>) -> Result<u64> {
    let v = v
        .and_then(|s| s.to_str())
        .ok_or_else(|| anyhow!("--min-size requires a number"))?;
    v.parse()
        .map_err(|_| anyhow!("--min-size: not a number: {v}"))
}

fn short_options(arg: &OsStr) -> Option<(bool, bool)> {
    let flags = arg.as_encoded_bytes().strip_prefix(b"-")?;
    if flags.is_empty() {
        return None;
    }
    let mut quiet = false;
    for (i, &flag) in flags.iter().enumerate() {
        match flag {
            b'q' => quiet = true,
            b'd' | b'f' => {}
            b'b' | b'B' => return Some((quiet, i + 1 == flags.len())),
            _ => return None,
        }
    }
    Some((quiet, false))
}

pub(crate) fn from_option(args: &[OsString], i: usize) -> Result<Option<(PathBuf, usize)>> {
    match args[i].to_str() {
        Some("--from") => {
            let path = args
                .get(i + 1)
                .ok_or_else(|| anyhow!("--from requires a path"))?;
            Ok(Some((PathBuf::from(path), 2)))
        }
        Some(s) if s.starts_with("--from=") => Ok(Some((PathBuf::from(&s[7..]), 1))),
        _ => Ok(None),
    }
}

pub fn parse(args: &[OsString]) -> Result<AddArgs> {
    let mut a = AddArgs {
        min_size: DEFAULT_MIN_SIZE,
        ..Default::default()
    };
    let mut positional: Vec<OsString> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if let Some((quiet, needs_value)) = short_options(arg) {
            let end = i + 1 + usize::from(needs_value);
            let options = args
                .get(i..end)
                .ok_or_else(|| anyhow!("{} requires a value", arg.to_string_lossy()))?;
            a.quiet |= quiet;
            a.forward.extend_from_slice(options);
            a.git_args.extend_from_slice(options);
            i = end;
            continue;
        }
        if let Some((from, used)) = from_option(args, i)? {
            a.from = Some(from);
            i += used;
            continue;
        }
        match arg.to_str() {
            Some("--") => {
                a.separator = true;
                a.git_args.push(arg.clone());
                for r in &args[i + 1..] {
                    positional.push(r.clone());
                    a.git_args.push(r.clone());
                }
                break;
            }
            Some("-v" | "--verbose") => a.verbose = true,
            Some("--warm") => a.warm = true,
            Some("--no-warm") => a.warm = false,
            Some("--no-cow") => a.no_cow = true,
            Some("--into-volume") => a.into_volume = true,
            Some("--overlay") => a.overlay = true,
            Some("--windows-clone") => a.windows_clone = true,
            Some("--no-volume") => a.no_volume = true,
            Some("--sparse") => {
                i += 1;
                a.sparse.push(
                    args.get(i)
                        .ok_or_else(|| anyhow!("--sparse requires a directory"))?
                        .clone(),
                );
            }
            Some(s) if s.starts_with("--sparse=") => a.sparse.push(OsString::from(&s[9..])),
            Some("--min-size") => {
                i += 1;
                a.min_size = parse_size(args.get(i))?;
            }
            Some(s) if s.starts_with("--min-size=") => {
                a.min_size = parse_size(Some(&OsString::from(&s[11..])))?;
            }
            Some(s) if s.starts_with("--no-c") && "--no-checkout".starts_with(s) => {
                a.no_checkout = true;
                a.git_args.push(arg.clone());
            }
            Some(s) if s.starts_with("--c") && "--checkout".starts_with(s) => {
                a.no_checkout = false;
                a.git_args.push(arg.clone());
            }
            Some(s) if s.starts_with("--o") && "--orphan".starts_with(s) => {
                a.orphan = true;
                a.git_args.push(arg.clone());
            }
            Some(s) if s.starts_with("--no-o") && "--no-orphan".starts_with(s) => {
                a.orphan = false;
                a.git_args.push(arg.clone());
            }
            Some(s)
                if (s.starts_with("--q") && "--quiet".starts_with(s))
                    || (s.starts_with("--no-q") && "--no-quiet".starts_with(s)) =>
            {
                a.quiet = !s.starts_with("--no-");
                a.forward.push(arg.clone());
                a.git_args.push(arg.clone());
            }
            Some(s) if s.starts_with("--reas") && "--reason".starts_with(s) => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| anyhow!("{} requires a value", arg.to_string_lossy()))?;
                for x in [arg, v] {
                    a.forward.push(x.clone());
                    a.git_args.push(x.clone());
                }
                i += 1;
            }
            Some(s) if s.starts_with('-') && s.len() > 1 => {
                a.forward.push(arg.clone());
                a.git_args.push(arg.clone());
            }
            _ => {
                positional.push(arg.clone());
                a.git_args.push(arg.clone());
            }
        }
        i += 1;
    }
    if positional.len() > 2 {
        bail!("unexpected argument {:?}", positional[2]);
    }
    let mut pos = positional.into_iter();
    a.path = pos.next();
    a.commitish = pos.next();
    Ok(a)
}

pub fn run(args: &[OsString]) -> Result<i32> {
    let a = parse(args)?;
    if a.path.is_none() {
        bail!("usage: sharetree add [<options>] <path> [<commit-ish>]");
    }
    if !a.sparse.is_empty() && (a.no_checkout || a.orphan || a.overlay) {
        bail!("--sparse cannot be combined with --no-checkout, --orphan or --overlay");
    }
    let (code, made) = if a.overlay {
        #[cfg(target_os = "linux")]
        {
            if a.into_volume || a.windows_clone {
                bail!("--overlay cannot be combined with --into-volume or --windows-clone");
            }
            crate::overlay::add(&a)?
        }
        #[cfg(not(target_os = "linux"))]
        bail!("--overlay (fuse-overlayfs) is available on Linux only")
    } else {
        dispatch(&a)?
    };
    if code == 0 && !a.quiet {
        crate::advise::print_add_hint(&made);
    }
    Ok(code)
}

const REGISTERING: &str = "SHARETREE_REGISTERING";

const NO_CLONE: &str =
    "copy-on-write worktrees are not enabled on this platform (ReFS block cloning is off by default, see README)";

enum CheckoutOutcome {
    Populated(i32),
    Unpopulated(i32),
    Delegated(ExitStatus),
}

impl CheckoutOutcome {
    fn code(&self) -> i32 {
        match *self {
            Self::Populated(code) | Self::Unpopulated(code) => code,
            Self::Delegated(status) => status.code().unwrap_or(1),
        }
    }
}

fn dispatch(a: &AddArgs) -> Result<(i32, PathBuf)> {
    let cwd = std::env::current_dir()?;
    let dest = cwd.join(a.path.as_ref().expect("checked by caller"));
    let plain = |why: &str| Ok((delegate(a, &cwd, why)?.code(), dest.clone()));
    let common = match git::context_override() {
        None => git::common_dir(&cwd).ok(),
        Some(_) => None,
    };
    if let Some(common) = &common {
        recover_interrupted(a, &cwd, common, &dest);
    }

    let cfg = cfg!(windows).then(Config::load);
    let clone_enabled = cfg!(unix)
        || (cfg!(windows)
            && (a.windows_clone || matches!(&cfg, Some(Ok(c)) if c.windows_clone == Some(true))));
    if a.windows_clone && cfg!(unix) {
        eprintln!("sharetree: --windows-clone has no effect outside Windows");
    }
    #[cfg(windows)]
    if clone_enabled && !a.quiet {
        eprintln!("sharetree: note: {}", crate::winclone::NOTE);
    }

    let opt_out = if a.no_cow {
        Some("--no-cow given")
    } else if a.no_checkout {
        Some("--no-checkout: there is nothing to clone")
    } else if a.orphan {
        Some("--orphan: there is nothing to clone")
    } else {
        None
    };
    if let Some(why) = opt_out.filter(|_| clone_enabled) {
        return plain(why);
    }
    if let Some(var) = git::context_override() {
        return plain(&format!("{var} is set"));
    }
    if opt_out.is_some() {
        return plain(NO_CLONE);
    }
    if clone_enabled && std::env::var_os("SHARETREE_FORCE_FALLBACK").is_some() {
        return plain("SHARETREE_FORCE_FALLBACK is set");
    }
    let Some(common) = common else {
        return plain(if clone_enabled {
            "not inside a git repository"
        } else {
            NO_CLONE
        });
    };
    if clone_enabled {
        if git::config_bool(&cwd, "core.splitIndex")? == Some(true) {
            return plain("core.splitIndex is enabled");
        }
        for hook in ["reference-transaction", "post-index-change"] {
            if git::hook_exists(&cwd, hook)? {
                return plain(&format!("a {hook} hook is installed"));
            }
        }
    }

    let trace = Trace::new(a.verbose);
    let probe = CloneProbe::at(&dest, clone_enabled, &trace);
    let cfg = cfg.unwrap_or_else(Config::load).unwrap_or_else(|e| {
        eprintln!("sharetree: warning: ignoring the config: {e:#}");
        Config::default()
    });
    let volume = cfg.volume_for(&common);
    let dest_in_volume =
        volume.is_some_and(|v| in_mount(&dest, volume::current_state(v).mountpoint()));
    let decision = backend::decide(
        &backend::Inputs {
            probe_ok: probe.succeeded(),
            dest_in_volume,
            volume,
            auto_volume: cfg.auto_volume_for(&common),
            into_volume: a.into_volume,
            no_volume: a.no_volume,
        },
        backend::Platform::current(),
    );
    trace.note(format!("backend: {decision:?}"));
    let fallback = |hint| Ok((probe.fallback(a, &cwd, &hint)?.code(), dest.clone()));
    let v = match decision {
        Decision::Fail(msg) => bail!(msg),
        Decision::Reflink => {
            let outcome = probe.create(a, &cwd, &dest, None, &trace)?;
            return Ok((outcome.code(), dest));
        }
        Decision::Plain(hint) => return fallback(hint),
        Decision::Volume(v) => v,
        Decision::Ask(v) => {
            if !can_prompt() {
                return fallback(Hint::VolumeUndecided(v.name.clone()));
            }
            if !ask_volume(&v.name, &dest, &common)?.use_volume() {
                return fallback(Hint::None);
            }
            v
        }
    };

    let placement = Placement::prepare(a, &cwd, &common, &dest, v)?;
    let outcome = if clone_enabled {
        #[cfg(any(unix, windows))]
        {
            let donor = engine::ensure_seed(&cwd, &placement.repo_root, a, &trace)?;
            let relocated_probe =
                (placement.real != dest).then(|| CloneProbe::at(&placement.real, true, &trace));
            relocated_probe.as_ref().unwrap_or(&probe).create(
                &placement.args,
                &cwd,
                &placement.real,
                Some(&donor),
                &trace,
            )?
        }
        #[cfg(not(any(unix, windows)))]
        unreachable!("the clone engine is unavailable")
    } else {
        delegate(
            &placement.args,
            &cwd,
            "placing the worktree in the Dev Drive (sharetree does not block-clone on Windows yet)",
        )?
    };
    let code = outcome.code();
    if placement.has_checkout(&outcome, &cwd) {
        let quiet = a.quiet || (dest_in_volume && probe.succeeded());
        if let Err(err) = placement.finish(v, quiet) {
            if code == 0 {
                return Err(err);
            }
            eprintln!(
                "sharetree: warning: could not publish the worktree at {} ({err:#}). The checkout lives at {}",
                dest.display(),
                placement.real.display()
            );
        }
    }
    Ok((code, placement.real))
}

fn in_mount(dest: &Path, mountpoint: Option<&Path>) -> bool {
    mountpoint.is_some_and(|mp| util::is_within(&util::nearest_existing(dest), mp))
}

enum CloneProbe {
    Succeeded(PathBuf),
    Failed { anchor: PathBuf, reason: String },
    Disabled,
}

impl CloneProbe {
    fn at(dest: &Path, enabled: bool, trace: &Trace) -> Self {
        if !enabled {
            return Self::Disabled;
        }
        let anchor = util::nearest_existing(dest.parent().unwrap_or(dest));
        let t = Instant::now();
        #[cfg(any(unix, windows))]
        let result = crate::reflink::probe(&anchor);
        #[cfg(not(any(unix, windows)))]
        let result = Err(NO_CLONE.to_owned());
        trace.phase("probe", t);
        match result {
            Ok(()) => Self::Succeeded(anchor),
            Err(reason) => Self::Failed { anchor, reason },
        }
    }

    fn succeeded(&self) -> bool {
        matches!(self, Self::Succeeded(_))
    }

    fn fallback(&self, a: &AddArgs, cwd: &Path, hint: &Hint) -> Result<CheckoutOutcome> {
        let (reason, fs) = match self {
            Self::Failed { anchor, reason } => {
                let fs = fs_label(anchor);
                (
                    format!("{} ({fs}) cannot reflink: {reason}", anchor.display()),
                    fs,
                )
            }
            _ => (NO_CLONE.to_owned(), "NTFS"),
        };
        let outcome = delegate(a, cwd, &reason)?;
        if !a.quiet {
            if let Some(t) = backend::hint_text(hint, fs) {
                eprintln!("sharetree: {t}");
            }
        }
        Ok(outcome)
    }

    fn create(
        &self,
        a: &AddArgs,
        cwd: &Path,
        dest: &Path,
        donor: Option<&Path>,
        trace: &Trace,
    ) -> Result<CheckoutOutcome> {
        #[cfg(any(unix, windows))]
        if let Self::Succeeded(anchor) = self {
            return engine::create(a, cwd, dest, anchor, donor, trace);
        }
        self.fallback(a, cwd, &Hint::None)
    }
}

fn can_prompt() -> bool {
    use std::io::IsTerminal;
    std::env::var_os("SHARETREE_NO_PROMPT").is_none_or(|v| v.is_empty() || v == "0")
        && std::io::stdin().is_terminal()
        && std::io::stderr().is_terminal()
}

fn ask_volume(v: &str, dest: &Path, common: &Path) -> Result<backend::Answer> {
    use std::io::{BufRead, Write};
    let anchor = util::nearest_existing(dest.parent().unwrap_or(dest));
    let fs = fs_label(&anchor);
    eprintln!(
        "sharetree: {} ({fs}) cannot share blocks between files, so git would write a full \
         checkout there.\n\
         sharetree: volume '{v}' can hold this worktree instead (it shares blocks with a seed \
         checkout; a symlink is left at {}).",
        anchor.display(),
        dest.display()
    );
    let stdin = std::io::stdin();
    let answer = loop {
        eprint!("Use volume '{v}'? {} [n]: ", backend::ASK_CHOICES);
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        if stdin.lock().read_line(&mut line)? == 0 {
            eprintln!();
            break backend::Answer::NotNow;
        }
        match backend::parse_answer(&line) {
            Some(a) => break a,
            None => eprintln!("sharetree: please answer y, a, n or v"),
        }
    };
    if let Some(on) = answer.persist() {
        Config::update(|cfg| {
            cfg.repo_mut(common).auto_volume = Some(on);
            Ok(())
        })?;
        let p = crate::config::config_path().unwrap_or_default();
        eprintln!(
            "sharetree: saved auto_volume = {on} for this repository in {} \
             (change it with `sharetree setup auto on|off --repo`)",
            p.display()
        );
    }
    Ok(answer)
}

fn fs_label(p: &Path) -> &'static str {
    #[cfg(target_os = "linux")]
    {
        crate::linux::fs_name(p)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = p;
        "this filesystem"
    }
}

struct Placement {
    requested: PathBuf,
    real: PathBuf,
    repo_root: PathBuf,
    args: AddArgs,
    #[cfg(unix)]
    reservation: Option<AliasTarget>,
    _volume_lock: std::fs::File,
}

#[cfg(unix)]
struct AliasTarget {
    path: PathBuf,
    directory: std::fs::File,
}

#[cfg(unix)]
impl AliasTarget {
    fn reserve(parent: &Path, name: &str) -> Result<Self> {
        loop {
            let path = volume::unique_child(parent, name);
            match std::fs::create_dir(&path) {
                Ok(()) => {
                    let directory = std::fs::File::open(&path)
                        .inspect_err(|_| {
                            let _ = std::fs::remove_dir(&path);
                        })
                        .with_context(|| format!("opening {}", path.display()))?;
                    return Ok(Self { path, directory });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(err).with_context(|| format!("creating {}", path.display()))
                }
            }
        }
    }

    fn still_owns_path(&self) -> bool {
        use std::os::unix::fs::MetadataExt;

        self.directory.metadata().is_ok_and(|held| {
            self.path
                .symlink_metadata()
                .is_ok_and(|current| current.dev() == held.dev() && current.ino() == held.ino())
        })
    }
}

#[cfg(unix)]
impl Drop for AliasTarget {
    fn drop(&mut self) {
        if self.still_owns_path() {
            let _ = std::fs::remove_dir(&self.path);
        }
    }
}

impl Placement {
    fn prepare(
        a: &AddArgs,
        cwd: &Path,
        common: &Path,
        requested: &Path,
        v: &Volume,
    ) -> Result<Self> {
        let volume_lock = crate::config::lock_volume_use()?;
        let cfg = Config::load()?;
        let current = cfg
            .volume_for(common)
            .filter(|current| current.name == v.name && current.image == v.image)
            .with_context(|| format!("volume '{}' changed while preparing the worktree", v.name))?;
        let mp = volume::mount_any(current, a.quiet)?;
        let main = git::list_worktrees(cwd)?
            .into_iter()
            .find(|w| w.is_main)
            .map(|w| w.path)
            .unwrap_or_else(|| common.to_path_buf());
        let repo_root = volume::worktrees_root(current, &mp).join(volume::repo_id(common, &main));
        std::fs::create_dir_all(&repo_root)
            .with_context(|| format!("creating {}", repo_root.display()))?;
        #[cfg(unix)]
        let mut reservation = None;
        let real = if in_mount(requested, Some(&mp)) {
            requested.to_path_buf()
        } else {
            if let Ok(md) = requested.symlink_metadata() {
                let empty_dir = md.is_dir()
                    && std::fs::read_dir(requested).is_ok_and(|mut r| r.next().is_none());
                if !empty_dir {
                    bail!(
                        "'{}' already exists (the worktree would live in the volume, with a symlink here)",
                        requested.display()
                    );
                }
            }
            let name = requested
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "worktree".into());
            #[cfg(unix)]
            {
                let target = AliasTarget::reserve(&repo_root, &name)?;
                let real = target.path.clone();
                reservation = Some(target);
                real
            }
            #[cfg(not(unix))]
            volume::unique_child(&repo_root, &name)
        };
        let reason = volume::volume_lock_reason(&v.name);
        let mut args = a.relocated(&real, Some(&reason));
        args.requested = Some(requested.to_path_buf());
        Ok(Self {
            requested: requested.to_path_buf(),
            real,
            repo_root,
            args,
            #[cfg(unix)]
            reservation,
            _volume_lock: volume_lock,
        })
    }

    fn has_checkout(&self, outcome: &CheckoutOutcome, cwd: &Path) -> bool {
        #[cfg(not(unix))]
        let _ = cwd;
        match outcome {
            CheckoutOutcome::Populated(_) => true,
            CheckoutOutcome::Unpopulated(_) => false,
            CheckoutOutcome::Delegated(status) if status.success() => true,
            #[cfg(unix)]
            CheckoutOutcome::Delegated(status)
                if status.code().is_some()
                    && self
                        .reservation
                        .as_ref()
                        .is_some_and(AliasTarget::still_owns_path)
                    && self.real.join(".git").is_file() =>
            {
                let real = util::canon(&self.real);
                git::list_worktrees(cwd).is_ok_and(|worktrees| {
                    worktrees
                        .iter()
                        .any(|w| !w.is_main && !w.prunable && util::canon(&w.path) == real)
                })
            }
            CheckoutOutcome::Delegated(_) => false,
        }
    }

    fn finish(&self, v: &Volume, quiet: bool) -> Result<()> {
        let linked = cfg!(unix) && self.real != self.requested;
        if self.real != self.requested && self.requested.is_dir() {
            let _ = std::fs::remove_dir(&self.requested);
        }
        #[cfg(unix)]
        if linked {
            if let Some(parent) = self.requested.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::os::unix::fs::symlink(&self.real, &self.requested)
                .with_context(|| format!("creating the symlink {}", self.requested.display()))?;
        }
        if !quiet {
            eprintln!(
                "sharetree: the worktree lives in volume '{}' at {}{}",
                v.name,
                self.real.display(),
                if linked {
                    format!(" (symlink: {})", self.requested.display())
                } else {
                    String::new()
                }
            );
        }
        Ok(())
    }
}

#[cfg(unix)]
fn include_donor(a: &AddArgs, cwd: &Path, dest: &Path) -> Option<PathBuf> {
    if a.internal || a.no_cow || a.no_checkout || a.orphan || git::context_override().is_some() {
        return None;
    }
    let from = a
        .from
        .as_ref()
        .map_or_else(|| cwd.to_path_buf(), |f| cwd.join(f));
    let top = git::toplevel(&from).ok()?;
    (util::canon(&top) != util::canon(dest) && top.join(include::LIST_FILE).is_file())
        .then_some(top)
}

#[cfg(unix)]
fn place_includes(a: &AddArgs, donor: &Path, dest: &Path, trace: &Trace) {
    let t = Instant::now();
    let mut report = include::Report::default();
    let result = include::apply(donor, dest, &mut report);
    trace.phase("include", t);
    if !a.quiet {
        report.announce(donor);
    }
    if let Err(e) = result {
        eprintln!("sharetree: warning: the include list was not fully placed: {e:#}");
    }
}

fn set_sparse(dest: &Path, dirs: &[OsString]) -> Result<()> {
    let mut args: Vec<&OsStr> = ["sparse-checkout", "set", "--cone", "--"]
        .map(OsStr::new)
        .into();
    args.extend(dirs.iter().map(OsString::as_os_str));
    git::output(dest, &args).context("setting up the sparse checkout")?;
    Ok(())
}

fn add_args(a: &AddArgs, tail: &[OsString]) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    if a.internal {
        args.extend(["-c".into(), "core.hooksPath=/dev/null".into()]);
    }
    args.extend(["worktree".into(), "add".into()]);
    args.extend(tail.iter().cloned());
    args
}

fn registration_args(a: &AddArgs, dest: &OsStr) -> Vec<OsString> {
    let mut tail: Vec<OsString> = vec!["--no-checkout".into()];
    tail.extend(a.forward.iter().cloned());
    if a.separator {
        tail.push("--".into());
    }
    tail.push(dest.to_owned());
    tail.extend(a.commitish.iter().cloned());
    add_args(a, &tail)
}

fn register(cwd: &Path, args: &[OsString]) -> Result<ExitStatus> {
    let mut git = git::cmd(cwd);
    git.env(REGISTERING, "1").args(args);
    interrupt::status(&mut git).context("failed to run git")
}

fn branch_ref(name: &str) -> OsString {
    format!("refs/heads/{name}").into()
}

fn created_branch(forward: &[OsString]) -> Option<String> {
    let mut args = forward.iter();
    while let Some(arg) = args.next() {
        let Some(flags) = arg.to_str().and_then(|s| s.strip_prefix('-')) else {
            continue;
        };
        if flags.starts_with('-') {
            continue;
        }
        for (i, flag) in flags.char_indices() {
            match flag {
                'B' => return None,
                'b' => {
                    let attached = &flags[i + 1..];
                    return if attached.is_empty() {
                        args.next()?.to_str().map(String::from)
                    } else {
                        Some(attached.to_string())
                    };
                }
                _ => {}
            }
        }
    }
    None
}

struct CreatedBranch {
    name: String,
    sha: String,
}

impl CreatedBranch {
    fn planned(cwd: &Path, a: &AddArgs) -> Option<Self> {
        let name = created_branch(&a.forward)?;
        if git::rev_parse_commit(cwd, &branch_ref(&name)).is_ok() {
            return None;
        }
        let start = a.commitish.as_deref().unwrap_or(OsStr::new("HEAD"));
        let sha = git::rev_parse_commit(cwd, start).ok()?;
        Some(Self { name, sha })
    }

    fn delete(&self, cwd: &Path) {
        let Self { name, sha } = self;
        let r = branch_ref(name);
        if git::rev_parse_commit(cwd, &r).is_ok_and(|now| now == *sha) {
            if let Err(e) = git::output(
                cwd,
                &[
                    OsStr::new("update-ref"),
                    OsStr::new("-d"),
                    &r,
                    OsStr::new(sha),
                ],
            ) {
                eprintln!("sharetree: warning: could not delete the branch {name}: {e:#}");
            }
        }
    }
}

fn registration_interrupted(cwd: &Path, created: Option<&CreatedBranch>) -> Result<()> {
    if let Err(interrupted) = interrupt::check() {
        if let Some(branch) = created {
            branch.delete(cwd);
        }
        return Err(interrupted.into());
    }
    Ok(())
}

fn post_checkout(dest: &Path, target: &str) -> Result<i32> {
    let zero = "0".repeat(target.len());
    let mut hook = git::cmd(dest);
    hook.env("SHARETREE_IN_ADD", "1");
    hook.args(["hook", "run", "--ignore-missing", "post-checkout"]);
    hook.args(["--", zero.as_str(), target, "1"]);
    let status = interrupt::status(&mut hook).context("failed to run git")?;
    Ok(status.code().unwrap_or(1))
}

fn register_lock(cwd: &Path) -> Result<std::fs::File> {
    let path = git::common_dir(cwd)?.join("sharetree-register.lock");
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    f.lock()
        .with_context(|| format!("locking {}", path.display()))?;
    Ok(f)
}

fn begin_pending(
    a: &AddArgs,
    cwd: &Path,
    dest: &Path,
    created: Option<&CreatedBranch>,
) -> Option<(Pending, Record)> {
    let occupied = dest.symlink_metadata().is_ok()
        && std::fs::read_dir(dest).map_or(true, |mut entries| entries.next().is_some());
    if occupied || a.no_checkout || a.orphan || git::context_override().is_some() {
        return None;
    }
    let common = git::common_dir(cwd).ok()?;
    let start = a.commitish.as_deref().unwrap_or(OsStr::new("HEAD"));
    let record = Record {
        requested: util::absolutize(a.requested.as_deref().unwrap_or(dest), cwd),
        dest: dest.to_path_buf(),
        head: git::rev_parse_commit(cwd, start).unwrap_or_default(),
        branch: created.map(|branch| branch.name.clone()),
    };
    match Pending::begin(&common, &record) {
        Ok(pending) => pending.map(|pending| (pending, record)),
        Err(e) => {
            eprintln!("sharetree: warning: an interrupted add could not be resumed later: {e:#}");
            None
        }
    }
}

fn confirm_pending(pending: &mut Option<(Pending, Record)>, target: &str) {
    if let Some((pending, record)) = pending.as_mut().filter(|(_, r)| r.head != target) {
        record.head = target.to_owned();
        if let Err(e) = pending.write(record) {
            eprintln!("sharetree: warning: {e:#}");
        }
    }
}

fn recover_interrupted(a: &AddArgs, cwd: &Path, common: &Path, requested: &Path) {
    let found =
        pending::interrupted(common, &util::absolutize(requested, cwd)).unwrap_or_else(|e| {
            eprintln!("sharetree: warning: cannot look for an interrupted add: {e:#}");
            Vec::new()
        });
    for (pending, record) in found {
        let settled = clear_leftover(a, cwd, common, &record).unwrap_or_else(|e| {
            eprintln!(
                "sharetree: warning: cannot clear what an interrupted `sharetree add` left at {}: {e:#}",
                record.dest.display()
            );
            false
        });
        if !settled {
            std::mem::forget(pending);
        }
    }
}

fn clear_leftover(a: &AddArgs, cwd: &Path, common: &Path, record: &Record) -> Result<bool> {
    let dest = &record.dest;
    if rm::registered_admin(common, dest)?.is_some() {
        if dest.symlink_metadata().is_ok() {
            match pending::inspect(record)? {
                Leftover::Unfinished => {}
                Leftover::Complete => return Ok(true),
                Leftover::Foreign(why) => {
                    eprintln!(
                        "sharetree: an interrupted `sharetree add` left {}, and {why}; keeping it. \
                         Remove it with `sharetree rm -f -f {}` to start again",
                        dest.display(),
                        dest.display()
                    );
                    return Ok(false);
                }
            }
        } else if !dest.parent().is_some_and(Path::is_dir) {
            return Ok(false);
        }
        if !rollback_registration(cwd, dest, None) {
            return Ok(false);
        }
        if !a.quiet {
            eprintln!(
                "sharetree: removed the unfinished worktree an interrupted `sharetree add` left at {}",
                dest.display()
            );
        }
    } else if util::absolutize(dest, cwd) != record.requested {
        let _ = std::fs::remove_dir(dest);
    }
    let retried = created_branch(&a.forward).filter(|name| record.branch.as_ref() == Some(name));
    if let Some(name) = retried {
        let full = branch_ref(&name);
        let in_use = git::list_worktrees(cwd)?
            .iter()
            .any(|w| w.branch.as_deref().map(OsStr::new) == Some(full.as_os_str()));
        if !in_use {
            let sha = record.head.clone();
            CreatedBranch { name, sha }.delete(cwd);
        }
    }
    Ok(true)
}

fn rollback_registration(cwd: &Path, dest: &Path, created: Option<&CreatedBranch>) -> bool {
    let _lock = register_lock(cwd)
        .inspect_err(|e| {
            eprintln!("sharetree: warning: cannot lock worktree registration for cleanup: {e:#}");
        })
        .ok();
    let removed = git::output(
        cwd,
        &[
            OsStr::new("worktree"),
            OsStr::new("remove"),
            OsStr::new("--force"),
            OsStr::new("--force"),
            OsStr::new("--"),
            dest.as_os_str(),
        ],
    );
    if let Err(e) = removed {
        eprintln!("sharetree: warning: could not remove the unfinished worktree: {e:#}");
        return false;
    }
    if let Some(branch) = created {
        branch.delete(cwd);
    }
    true
}

fn undo_registration(
    cwd: &Path,
    dest: &Path,
    created: Option<&CreatedBranch>,
    pending: Option<(Pending, Record)>,
) {
    if !rollback_registration(cwd, dest, created) {
        std::mem::forget(pending);
    }
}

fn delegate_staged(a: &AddArgs, cwd: &Path, donor: Option<&Path>) -> Result<CheckoutOutcome> {
    #[cfg(not(unix))]
    let _ = donor;
    let dest = cwd.join(a.path.as_ref().expect("checked by caller"));
    let created = CreatedBranch::planned(cwd, a);
    let mut pending = begin_pending(a, cwd, &dest, created.as_ref());
    interrupt::begin();
    let status = register(cwd, &registration_args(a, dest.as_os_str()))?;
    if !status.success() {
        registration_interrupted(cwd, created.as_ref())?;
        return Ok(CheckoutOutcome::Delegated(status));
    }
    let populated = (|| -> Result<ExitStatus> {
        interrupt::pause("registered");
        interrupt::check()?;
        confirm_pending(
            &mut pending,
            &git::rev_parse_commit(&dest, OsStr::new("HEAD"))?,
        );
        if !a.sparse.is_empty() {
            set_sparse(&dest, &a.sparse)?;
        }
        interrupt::pause("checkout");
        interrupt::check()?;
        let mut reset = git::cmd(&dest);
        reset.args(["reset", "--hard", "--no-recurse-submodules"]);
        if a.quiet {
            reset.arg("--quiet");
        }
        let status = interrupt::status(reset.stdin(std::process::Stdio::null()))
            .context("failed to run git reset")?;
        interrupt::check()?;
        Ok(status)
    })();
    match populated {
        Ok(status) if status.success() => {
            drop(pending);
            interrupt::commit();
            let head = git::rev_parse_commit(&dest, OsStr::new("HEAD"))?;
            #[cfg(unix)]
            if let Some(donor) = donor {
                place_includes(a, donor, &dest, &Trace::new(a.verbose));
            }
            Ok(CheckoutOutcome::Populated(post_checkout(&dest, &head)?))
        }
        result => {
            undo_registration(cwd, &dest, created.as_ref(), pending);
            result.map(CheckoutOutcome::Delegated)
        }
    }
}

fn delegate(a: &AddArgs, cwd: &Path, why: &str) -> Result<CheckoutOutcome> {
    let nested = a.no_checkout && std::env::var_os(REGISTERING).is_some();
    if !a.quiet && !nested {
        eprintln!("sharetree: {why}; running plain `git worktree add`");
    }
    #[cfg(unix)]
    let donor = a
        .path
        .as_ref()
        .and_then(|path| include_donor(a, cwd, &cwd.join(path)));
    #[cfg(not(unix))]
    let donor: Option<PathBuf> = None;
    if !a.sparse.is_empty() {
        return delegate_staged(a, cwd, donor.as_deref());
    }
    let pending = a.path.as_ref().and_then(|path| {
        let created = CreatedBranch::planned(cwd, a);
        begin_pending(a, cwd, &cwd.join(path), created.as_ref())
    });
    let status = git::run_inherit(cwd, &add_args(a, &a.git_args))?;
    drop(pending);
    #[cfg(unix)]
    if let Some(donor) = donor.filter(|_| status.success()) {
        let dest = cwd.join(a.path.as_ref().expect("checked by caller"));
        place_includes(a, &donor, &dest, &Trace::new(a.verbose));
    }
    Ok(CheckoutOutcome::Delegated(status))
}

#[cfg(any(unix, windows))]
mod engine {
    use std::collections::{HashMap, HashSet};
    use std::ffi::{OsStr, OsString};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::ExitStatus;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;
    use std::time::Instant;

    use anyhow::{bail, Context, Result};

    use super::{delegate, AddArgs, CheckoutOutcome, CloneProbe, DEFAULT_MIN_SIZE};
    use crate::attrs;
    #[cfg(target_os = "macos")]
    use crate::dirclone;
    use crate::git::{self, Entry, Tree, MODE_EXEC};
    use crate::index;
    use crate::interrupt;
    use crate::reflink::{self, CloneError};
    use crate::util::{self, bytes_to_path, human, Trace};
    use crate::volume;

    #[derive(Clone, Debug)]
    struct Cand {
        path: PathBuf,
        head: String,
    }

    #[derive(Clone, Copy, Default, Eq, Ord, PartialEq, PartialOrd)]
    struct DonorScore {
        bytes: u64,
        files: usize,
    }

    impl DonorScore {
        fn plus(self, other: Self) -> Self {
            Self {
                bytes: self.bytes.saturating_add(other.bytes),
                files: self.files + other.files,
            }
        }
    }

    struct ScannedTarget {
        sha: String,
        tree: Tree,
    }

    struct DonorPlan<'a> {
        path: &'a Path,
        files: Vec<Planned<'a>>,
        score: DonorScore,
    }

    #[derive(Default)]
    struct SeedReport {
        donor: Option<PathBuf>,
        index_written: bool,
        planned: usize,
        cloned: usize,
        verified: usize,
        bytes: u64,
        unsupported: usize,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Lifecycle {
        Planned,
        Registered,
        Populated,
        Completed,
        RolledBack,
    }

    impl Lifecycle {
        fn advance(self, next: Self) -> Result<Self> {
            let allowed = matches!(
                (self, next),
                (Self::Planned, Self::Registered)
                    | (Self::Registered, Self::Populated)
                    | (Self::Populated, Self::Completed)
                    | (Self::Registered, Self::RolledBack)
                    | (Self::Populated, Self::RolledBack)
            );
            if allowed {
                Ok(next)
            } else {
                bail!("invalid worktree lifecycle transition: {self:?} -> {next:?}")
            }
        }
    }

    pub(super) fn ensure_seed(
        cwd: &Path,
        repo_root: &Path,
        a: &AddArgs,
        trace: &Trace,
    ) -> Result<PathBuf> {
        let seed = repo_root.join(volume::SEED_DIR);
        let lock = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(seed.with_extension("lock"))
            .with_context(|| format!("opening the volume seed lock in {}", repo_root.display()))?;
        lock.lock()
            .with_context(|| format!("locking the volume seed in {}", repo_root.display()))?;
        super::recover_interrupted(a, cwd, &git::common_dir(cwd)?, &seed);
        let rev = a
            .commitish
            .clone()
            .unwrap_or_else(|| OsString::from("HEAD"));
        let commit = git::rev_parse_commit(cwd, &rev)
            .or_else(|_| git::rev_parse_commit(cwd, OsStr::new("HEAD")))?;
        let wts = git::list_worktrees(cwd)?;
        if let Some(w) = wts
            .iter()
            .find(|w| util::canon(&w.path) == util::canon(&seed))
        {
            if seed.join(".git").is_file() {
                if w.head.as_deref() != Some(commit.as_str()) {
                    let clean =
                        git::output(&seed, &["status", "--porcelain", "--untracked-files=no"])
                            .is_ok_and(|o| o.is_empty());
                    let t = Instant::now();
                    if clean {
                        let ok = git::cmd(&seed)
                            .args([
                                "-c",
                                "core.hooksPath=/dev/null",
                                "checkout",
                                "-q",
                                "--detach",
                                &commit,
                            ])
                            .stdin(std::process::Stdio::null())
                            .status()
                            .is_ok_and(|s| s.success());
                        if !ok {
                            eprintln!(
                                "sharetree: warning: could not advance the seed {}",
                                seed.display()
                            );
                        }
                    } else {
                        eprintln!(
                            "sharetree: warning: the seed {} has local changes; leaving it at its commit",
                            seed.display()
                        );
                    }
                    trace.phase("advance seed", t);
                }
                return Ok(seed);
            }
            git::output(
                cwd,
                &[
                    OsStr::new("worktree"),
                    OsStr::new("remove"),
                    OsStr::new("--force"),
                    OsStr::new("--force"),
                    seed.as_os_str(),
                ],
            )?;
        }
        if !a.quiet {
            eprintln!(
                "sharetree: creating the volume's seed checkout {} (once per repository; later worktrees share its blocks)",
                seed.display()
            );
        }
        let base = AddArgs {
            quiet: true,
            internal: true,
            min_size: DEFAULT_MIN_SIZE,
            forward: vec!["-q".into(), "--detach".into()],
            commitish: Some(OsString::from(&commit)),
            ..Default::default()
        };
        let sa = base.relocated(&seed, Some(volume::SEED_LOCK_REASON));
        let t = Instant::now();
        let probe = CloneProbe::at(&seed, true, trace);
        let outcome = probe.create(&sa, cwd, &seed, None, trace)?;
        trace.phase("seed", t);
        if outcome.code() != 0 {
            bail!("creating the seed checkout {} failed", seed.display());
        }
        Ok(seed)
    }

    pub(super) fn create(
        a: &AddArgs,
        cwd: &Path,
        dest: &Path,
        anchor: &Path,
        preferred_donor: Option<&Path>,
        trace: &Trace,
    ) -> Result<CheckoutOutcome> {
        let dest_arg = a.path.as_ref().expect("checked by caller");
        let dev =
            util::device_id(anchor).context("cannot identify the destination's filesystem")?;

        let wts = git::list_worktrees(cwd)?;
        let cands = match &a.from {
            Some(from) => {
                let from = cwd.join(from);
                let top =
                    git::toplevel(&from).with_context(|| format!("--from {}", from.display()))?;
                let head = git::rev_parse_commit(&top, OsStr::new("HEAD"))?;
                if util::device_id(&top) != Some(dev) {
                    return delegate(
                        a,
                        cwd,
                        "the --from worktree is on a different filesystem than the destination",
                    );
                }
                vec![Cand { path: top, head }]
            }
            None => {
                let mut c = candidates(&wts, cwd, dest, dev);
                if let Some(seed) = preferred_donor {
                    if let Some(w) = wts
                        .iter()
                        .find(|w| util::canon(&w.path) == util::canon(seed))
                    {
                        if let Some(head) = &w.head {
                            if util::device_id(&w.path) == Some(dev) {
                                c.retain(|x| util::canon(&x.path) != util::canon(seed));
                                c.insert(
                                    0,
                                    Cand {
                                        path: w.path.clone(),
                                        head: head.clone(),
                                    },
                                );
                            }
                        }
                    }
                }
                c
            }
        };
        if cands.is_empty() {
            return delegate(a, cwd, "no donor worktree on the same filesystem");
        }
        trace.note(format!(
            "candidates: {}",
            cands
                .iter()
                .map(|c| c.path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));

        let guess_rev = a
            .commitish
            .clone()
            .unwrap_or_else(|| OsString::from("HEAD"));
        let guess = git::rev_parse_commit(cwd, &guess_rev).ok();
        let add_args = super::registration_args(a, dest_arg);
        let lock = match super::register_lock(cwd) {
            Ok(lock) => lock,
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::Unsupported) =>
            {
                return delegate(
                    a,
                    cwd,
                    &format!("filesystem locking is unavailable for worktree registration: {e:#}"),
                );
            }
            Err(e) => return Err(e.context("cannot lock worktree registration")),
        };
        let created = super::CreatedBranch::planned(cwd, a);
        let mut pending = super::begin_pending(a, cwd, dest, created.as_ref());
        interrupt::begin();
        let t = Instant::now();
        let (status, early) = std::thread::scope(|s| {
            let h = s.spawn(move || {
                let _lock = lock;
                super::register(cwd, &add_args)
            });
            let early = guess.as_deref().map(|sha| scan_target(cwd, sha));
            (h.join().expect("git worktree add thread"), early)
        });
        let status = status?;
        if !status.success() {
            super::registration_interrupted(cwd, created.as_ref())?;
            return Ok(CheckoutOutcome::Unpopulated(status.code().unwrap_or(1)));
        }
        let mut lifecycle = Lifecycle::Planned.advance(Lifecycle::Registered)?;
        trace.phase("register+scan target", t);

        let prepared = (|| -> Result<_> {
            interrupt::pause("registered");
            interrupt::check()?;
            if !a.sparse.is_empty() {
                super::set_sparse(dest, &a.sparse)?;
            }
            let target = git::rev_parse_commit(dest, OsStr::new("HEAD"))?;
            super::confirm_pending(&mut pending, &target);
            let scanned = match early {
                Some(Ok(scanned)) if scanned.sha == target => Ok(scanned),
                _ => scan_target(cwd, &target),
            };
            let mut report = scanned
                .and_then(|scanned| seed(dest, &scanned, &cands, a, trace))
                .unwrap_or_else(|e| {
                    eprintln!("sharetree: warning: seeding skipped: {e:#}");
                    SeedReport::default()
                });
            interrupt::pause("checkout");
            interrupt::check()?;
            let t = Instant::now();
            let status = checkout(dest, a, &mut report)?;
            interrupt::check()?;
            trace.phase("checkout", t);
            Ok((status, target, report))
        })();
        let (target, report) = match prepared {
            Ok((status, target, report)) if status.success() => {
                lifecycle = lifecycle.advance(Lifecycle::Populated)?;
                drop(pending);
                interrupt::commit();
                (target, report)
            }
            Ok((status, _, _)) => {
                let _ = lifecycle.advance(Lifecycle::RolledBack);
                super::undo_registration(cwd, dest, created.as_ref(), pending);
                return Ok(CheckoutOutcome::Unpopulated(status.code().unwrap_or(1)));
            }
            Err(e) => {
                let _ = lifecycle.advance(Lifecycle::RolledBack);
                super::undo_registration(cwd, dest, created.as_ref(), pending);
                return Err(e);
            }
        };

        #[cfg(unix)]
        if let Some(donor) = super::include_donor(a, cwd, dest) {
            super::place_includes(a, &donor, dest, trace);
        }

        let warm_failure = match &report.donor {
            _ if !a.warm => None,
            Some(donor) if report.verified > 0 || report.planned == 0 => {
                #[cfg(unix)]
                {
                    crate::warm::run(donor, dest, &wts, a.quiet, trace).err()
                }
                #[cfg(not(unix))]
                {
                    let _ = (donor, &wts);
                    eprintln!("sharetree: --warm is not available on this platform");
                    None
                }
            }
            _ => {
                eprintln!("sharetree: --warm skipped: no donor worktree we could reflink from (caches are never byte-copied)");
                None
            }
        };

        let hook_code = if a.internal {
            0
        } else {
            super::post_checkout(dest, &target)?
        };
        let warm_error = match warm_failure {
            Some(err) if hook_code == 0 => Some(err),
            Some(err) => {
                eprintln!("sharetree: warning: --warm failed: {err:#}");
                None
            }
            None => None,
        };
        if !a.quiet {
            summary(dest, &report);
        }
        trace.total();
        if let Some(err) = warm_error {
            return Err(err);
        }
        let _ = lifecycle.advance(Lifecycle::Completed)?;
        Ok(CheckoutOutcome::Populated(hook_code))
    }

    fn summary(dest: &Path, r: &SeedReport) {
        let total = git::ls_files_stage(dest).map(|v| v.len()).unwrap_or(0);
        match &r.donor {
            None => eprintln!(
                "sharetree: no usable donor; git wrote all {total} files (same as `git worktree add`)"
            ),
            Some(d) => {
                let mut msg = format!(
                    "sharetree: reflinked {} of {} files ({}) from {}; git wrote the other {}",
                    r.verified,
                    total,
                    human(r.bytes),
                    d.display(),
                    total.saturating_sub(r.verified)
                );
                if r.cloned > r.verified {
                    msg.push_str(&format!(
                        " ({} clones failed verification)",
                        r.cloned - r.verified
                    ));
                }
                if r.unsupported > 0 {
                    msg.push_str(&format!(
                        " ({} files could not be reflinked)",
                        r.unsupported
                    ));
                }
                eprintln!("{msg}");
            }
        }
    }

    fn candidates(wts: &[git::Worktree], cwd: &Path, dest: &Path, dev: u64) -> Vec<Cand> {
        let mut first = Vec::new();
        let mut others = Vec::new();
        for w in wts {
            let Some(head) = &w.head else { continue };
            if w.bare || w.prunable || util::canon(&w.path) == util::canon(dest) {
                continue;
            }
            let Ok(md) = fs::metadata(&w.path) else {
                continue;
            };
            if util::device_id(&w.path) != Some(dev) {
                continue;
            }
            let c = Cand {
                path: w.path.clone(),
                head: head.clone(),
            };
            if util::is_within(cwd, &w.path) {
                first.insert(0, c);
            } else if w.is_main {
                first.push(c);
            } else {
                let mtime = md.modified().ok();
                others.push((mtime, c));
            }
        }
        first.sort_by_key(|c| {
            std::cmp::Reverse(
                c.path.components().count() * usize::from(util::is_within(cwd, &c.path)),
            )
        });
        others.sort_by_key(|o| std::cmp::Reverse(o.0));
        first
            .into_iter()
            .chain(others.into_iter().map(|(_, c)| c))
            .collect()
    }

    fn scan_target(repo: &Path, sha: &str) -> Result<ScannedTarget> {
        let tree = git::ls_tree(repo, sha)
            .with_context(|| format!("cannot list the target tree {sha}"))?;
        Ok(ScannedTarget {
            sha: sha.to_string(),
            tree,
        })
    }

    fn plan_donor<'a>(
        dest: &Path,
        scanned: &'a ScannedTarget,
        cands: &'a [Cand],
        a: &AddArgs,
        trace: &Trace,
    ) -> Result<Option<DonorPlan<'a>>> {
        let t = Instant::now();
        let target = &scanned.tree;
        let mut paths: Vec<_> = target
            .entries
            .iter()
            .filter(|(p, e)| e.is_regular() && e.size >= a.min_size && reusable_tree_path(p))
            .map(|(p, _)| p.as_slice())
            .collect();
        paths.sort_unstable();
        let reusable = attrs::reusable_paths(dest, &scanned.sha, &paths)?;
        paths.retain(|&p| reusable.contains(p));
        trace.phase("target eligibility", t);
        if paths.is_empty() && !a.warm {
            return Ok(None);
        }

        let t = Instant::now();
        let mut wanted: HashMap<&str, DonorScore> = HashMap::new();
        for (path, entry) in &target.entries {
            if reusable.contains(path) {
                let weight = wanted.entry(&entry.oid).or_default();
                weight.bytes = weight.bytes.saturating_add(entry.size);
                weight.files += 1;
            } else if a.warm && entry.is_regular() && reusable_tree_path(path) {
                wanted.entry(&entry.oid).or_default().files += 1;
            }
        }
        if wanted.is_empty() {
            return Ok(None);
        }
        let upper_bound = |tree: &Tree| {
            let mut seen = HashSet::new();
            tree.entries
                .iter()
                .filter_map(|(p, e)| {
                    wanted
                        .get_key_value(e.oid.as_str())
                        .filter(|_| e.is_regular() && reusable_tree_path(p))
                })
                .filter(|(oid, _)| seen.insert(**oid))
                .map(|(_, &weight)| weight)
                .fold(DonorScore::default(), DonorScore::plus)
        };
        let heads: HashSet<_> = cands.iter().map(|c| c.head.as_str()).collect();
        let other_heads: Vec<_> = heads
            .into_iter()
            .filter(|&head| head != scanned.sha)
            .collect();
        let chunk = other_heads
            .len()
            .div_ceil(util::workers(other_heads.len()))
            .max(1);
        let mut bounds: HashMap<_, _> = std::thread::scope(|s| {
            let upper_bound = &upper_bound;
            let workers: Vec<_> = other_heads
                .chunks(chunk)
                .map(|heads| {
                    s.spawn(move || {
                        heads
                            .iter()
                            .filter_map(|&head| {
                                let tree = git::ls_tree(dest, head).ok()?;
                                Some((head, upper_bound(&tree)))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|worker| worker.join().expect("ls-tree thread"))
                .collect()
        });
        bounds.insert(scanned.sha.as_str(), upper_bound(target));
        let mut ranked: Vec<_> = cands
            .iter()
            .filter_map(|c| Some((*bounds.get(c.head.as_str())?, c)))
            .collect();
        ranked.sort_by_key(|(bound, _)| std::cmp::Reverse(*bound));
        trace.phase("score donors", t);

        let mut donor = None;
        let mut best_score = DonorScore::default();
        for (bound, c) in ranked {
            if bound <= best_score {
                break;
            }
            let donor_tree;
            let tree = if c.head == scanned.sha {
                target
            } else {
                match git::ls_tree(dest, &c.head) {
                    Ok(tree) => donor_tree = tree,
                    Err(e) => {
                        trace.note(format!("skipping donor {}: {e:#}", c.path.display()));
                        continue;
                    }
                }
                &donor_tree
            };
            let t = Instant::now();
            let dirty = match git::changed_tracked_paths(&c.path, true) {
                Ok(paths) => paths,
                Err(e) => {
                    trace.note(format!("skipping donor {}: {e:#}", c.path.display()));
                    continue;
                }
            };
            trace.phase("donor status", t);
            let dirty_regular = dirty
                .iter()
                .filter(|path| tree.entries.get(*path).is_some_and(Entry::is_regular))
                .count();
            let total = tree.regular_count();
            if a.from.is_none() && dirty_regular > total / 2 {
                trace.note(format!(
                    "skipping donor {}: {} of {} tracked files differ from its HEAD",
                    c.path.display(),
                    dirty_regular,
                    total
                ));
                continue;
            }
            let mut sources = Vec::new();
            let mut by_oid: HashMap<&str, Option<&[u8]>> = HashMap::new();
            for (path, entry) in &tree.entries {
                if !wanted.contains_key(entry.oid.as_str())
                    || !entry.is_regular()
                    || dirty.contains(path)
                    || !reusable_tree_path(path)
                {
                    continue;
                }
                let Ok(md) = fs::symlink_metadata(c.path.join(bytes_to_path(path))) else {
                    continue;
                };
                if !reflink::is_plain_file(&md) {
                    continue;
                }
                if a.warm {
                    by_oid.entry(&entry.oid).or_default();
                }
                if !paths.is_empty() && entry.size >= a.min_size && md.len() == entry.size {
                    sources.push(path.as_slice());
                }
            }
            let available = match attrs::reusable_paths(&c.path, &c.head, &sources) {
                Ok(paths) => paths,
                Err(e) => {
                    trace.note(format!(
                        "cannot check donor attributes in {}: {e:#}",
                        c.path.display()
                    ));
                    HashSet::new()
                }
            };
            for path in &available {
                let src = by_oid.entry(&tree.entries[path].oid).or_default();
                let path = path.as_slice();
                *src = Some(src.map_or(path, |other| other.min(path)));
            }
            let score = by_oid
                .iter()
                .map(|(&oid, src)| {
                    let mut weight = wanted[oid];
                    if src.is_none() {
                        weight.bytes = 0;
                    }
                    weight
                })
                .fold(DonorScore::default(), DonorScore::plus);
            if score <= best_score {
                continue;
            }
            let files = paths
                .iter()
                .filter_map(|&dst| {
                    let entry = &target.entries[dst];
                    let src = if available.contains(dst) && tree.entries[dst].oid == entry.oid {
                        dst
                    } else {
                        by_oid.get(entry.oid.as_str()).copied().flatten()?
                    };
                    Some(Planned {
                        dst,
                        src: src.to_vec(),
                        entry,
                    })
                })
                .collect();
            best_score = score;
            donor = Some(DonorPlan {
                path: &c.path,
                files,
                score,
            });
        }
        Ok(donor)
    }

    struct Planned<'a> {
        dst: &'a [u8],
        src: Vec<u8>,
        entry: &'a Entry,
    }

    fn reusable_tree_path(path: &[u8]) -> bool {
        let name = std::str::from_utf8(path);
        if name.as_ref().is_ok_and(|name| {
            name.chars().any(|c| {
                matches!(c, '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}')
            })
        }) {
            return false;
        }
        if path
            .split(|b| matches!(b, b'/' | b'\\' | b':'))
            .any(|part| {
                let mut end = part.len();
                while end > 0 && matches!(part[end - 1], b'.' | b' ') {
                    end -= 1;
                }
                let part = &part[..end];
                part.eq_ignore_ascii_case(b".git") || part.eq_ignore_ascii_case(b"git~1")
            })
        {
            return false;
        }
        if cfg!(windows) && name.is_err() {
            return false;
        }
        path.split(|&b| b == b'/').all(|part| {
            !part.is_empty()
                && !matches!(part, b"." | b"..")
                && !part.contains(&0)
                && (!cfg!(windows) || reusable_windows_component(part))
        })
    }

    fn reusable_windows_component(part: &[u8]) -> bool {
        if part
            .iter()
            .any(|b| b.is_ascii_control() || b"<>:\"\\|?*~".contains(b))
            || part.last().is_some_and(|b| matches!(b, b'.' | b' '))
        {
            return false;
        }
        let stem = part
            .split(|&b| b == b'.')
            .next()
            .unwrap_or_default()
            .trim_ascii_end();
        if [
            b"CON".as_slice(),
            b"PRN",
            b"AUX",
            b"NUL",
            b"CONIN$",
            b"CONOUT$",
        ]
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
        {
            return false;
        }
        let numbered_device = stem.get(..3).is_some_and(|prefix| {
            prefix.eq_ignore_ascii_case(b"COM") || prefix.eq_ignore_ascii_case(b"LPT")
        }) && matches!(
            stem.get(3..),
            Some([b'0'..=b'9'] | b"\xc2\xb9" | b"\xc2\xb2" | b"\xc2\xb3")
        );
        !numbered_device
    }

    #[cfg(target_os = "macos")]
    fn ride_along<'a>(dest: &Path, scanned: &'a ScannedTarget, a: &AddArgs) -> Vec<Planned<'a>> {
        let entries = &scanned.tree.entries;
        let mut small: Vec<&[u8]> = entries
            .iter()
            .filter(|(p, e)| e.is_regular() && e.size < a.min_size && reusable_tree_path(p))
            .map(|(p, _)| p.as_slice())
            .collect();
        small.sort_unstable();
        let Ok(reusable) = attrs::reusable_paths(dest, &scanned.sha, &small) else {
            return Vec::new();
        };
        small
            .into_iter()
            .filter(|p| reusable.contains(*p))
            .map(|dst| Planned {
                dst,
                src: dst.to_vec(),
                entry: &entries[dst],
            })
            .collect()
    }

    fn seed(
        dest: &Path,
        scanned: &ScannedTarget,
        cands: &[Cand],
        a: &AddArgs,
        trace: &Trace,
    ) -> Result<SeedReport> {
        let mut report = SeedReport::default();
        let Some(donor) = plan_donor(dest, scanned, cands, a, trace)? else {
            trace.note("no donor with eligible files; plain checkout");
            return Ok(report);
        };
        let plan = donor.files;
        report.donor = Some(donor.path.to_path_buf());
        report.planned = plan.len();
        trace.note(format!(
            "donor {}: planned {} clones ({}, >= {} bytes, no conversions)",
            donor.path.display(),
            plan.len(),
            human(donor.score.bytes),
            a.min_size
        ));
        if plan.is_empty() {
            return Ok(report);
        }

        #[cfg(target_os = "macos")]
        let (plan, covered): (Vec<Planned<'_>>, HashSet<usize>) = {
            let t = Instant::now();
            let ride = ride_along(dest, scanned, a);
            let same: HashSet<&[u8]> = plan
                .iter()
                .chain(&ride)
                .filter(|p| p.src == p.dst)
                .map(|p| p.dst)
                .collect();
            let anchors: HashSet<&[u8]> = plan
                .iter()
                .filter(|p| p.src == p.dst)
                .map(|p| p.dst)
                .collect();
            let cloned = dirclone::clone_dirs(donor.path, dest, &same, &anchors, trace);
            trace.phase("clone dirs", t);
            let within = |p: &Planned<'_>| dirclone::within(&cloned, p.dst);
            let mut plan = plan;
            plan.extend(ride.into_iter().filter(within));
            report.planned = plan.len();
            let covered = plan
                .iter()
                .enumerate()
                .filter(|(_, p)| p.src == p.dst && within(p))
                .map(|(i, _)| i)
                .collect();
            (plan, covered)
        };

        let t = Instant::now();
        let mut dirs: Vec<&[u8]> = plan
            .iter()
            .filter_map(|p| p.dst.iter().rposition(|&b| b == b'/').map(|i| &p.dst[..i]))
            .collect();
        dirs.dedup();
        for dir in dirs {
            fs::create_dir_all(dest.join(bytes_to_path(dir)))
                .with_context(|| format!("mkdir {}", String::from_utf8_lossy(dir)))?;
        }
        trace.phase("mkdir", t);
        interrupt::pause("cloning");

        let t = Instant::now();
        let next = AtomicUsize::new(0);
        let stop = AtomicBool::new(false);
        let ok_count = AtomicUsize::new(0);
        let unsupported = AtomicUsize::new(0);
        let cloned: Mutex<Vec<usize>> = Mutex::new(Vec::with_capacity(plan.len()));
        let place = |i: usize, create_mode: u32| {
            let p = &plan[i];
            let dst = dest.join(bytes_to_path(p.dst));
            #[cfg(target_os = "macos")]
            {
                if covered.contains(&i) {
                    return reflink::reset_tracked(&dst, create_mode);
                }
            }
            reflink::clone_tracked(
                &donor.path.join(bytes_to_path(&p.src)),
                &dst,
                create_mode,
                p.entry.size,
            )
        };
        std::thread::scope(|s| {
            for _ in 0..util::workers(plan.len()) {
                s.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= plan.len() || stop.load(Ordering::Relaxed) || interrupt::pending() {
                            break;
                        }
                        let create_mode = if plan[i].entry.mode == MODE_EXEC {
                            0o777
                        } else {
                            0o666
                        };
                        match place(i, create_mode) {
                            Ok(()) => {
                                ok_count.fetch_add(1, Ordering::Relaxed);
                                mine.push(i);
                            }
                            Err(CloneError::Unsupported(_)) => {
                                let n = unsupported.fetch_add(1, Ordering::Relaxed) + 1;
                                if n >= 64 && ok_count.load(Ordering::Relaxed) == 0 {
                                    stop.store(true, Ordering::Relaxed);
                                }
                            }
                            Err(_) => {}
                        }
                    }
                    cloned.lock().expect("lock").extend(mine);
                });
            }
        });
        let mut cloned = cloned.into_inner().expect("lock");
        cloned.sort_unstable();
        report.cloned = cloned.len();
        report.unsupported = unsupported.load(Ordering::Relaxed);
        trace.phase("clone", t);
        if cloned.is_empty() || interrupt::pending() {
            return Ok(report);
        }

        let t = Instant::now();
        let fmt = git::object_format(dest)?;
        let next = AtomicUsize::new(0);
        let verified = Mutex::new(Vec::with_capacity(cloned.len()));
        std::thread::scope(|s| {
            for _ in 0..hash_workers(cloned.len()) {
                s.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let k = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&i) = cloned.get(k) else { break };
                        if interrupt::pending() {
                            break;
                        }
                        let p = &plan[i];
                        if let Some(clone) = index::verify_clone(dest, p.dst, p.entry, fmt) {
                            mine.push(clone);
                        }
                    }
                    verified.lock().expect("lock").extend(mine);
                });
            }
        });
        let verified = verified.into_inner().expect("lock");
        trace.phase("verify", t);
        if interrupt::pending() {
            return Ok(report);
        }

        let t = Instant::now();
        let seeded = index::seed_worktree(dest, verified, fmt)?;
        report.verified = seeded.entries;
        report.bytes = seeded.bytes;
        report.index_written = seeded.entries != 0;
        trace.phase("write index", t);
        Ok(report)
    }

    fn hash_workers(n_items: usize) -> usize {
        let cpus = std::thread::available_parallelism().map_or(4, |n| n.get());
        cpus.clamp(4, 16).min(n_items.max(1))
    }

    fn checkout(dest: &Path, a: &AddArgs, report: &mut SeedReport) -> Result<ExitStatus> {
        let mut git = git::cmd(dest);
        git.args(["-c", "checkout.workers=0"]);
        if a.internal {
            git.args(["-c", "core.hooksPath=/dev/null"]);
        }
        git.args(["reset", "--hard", "--no-recurse-submodules"]);
        if a.quiet {
            git.arg("--quiet");
        }
        git.stdin(std::process::Stdio::null());

        let mut status = interrupt::status(&mut git).context("failed to run git reset")?;
        if !status.success()
            && report.index_written
            && !git::succeeds(dest, &["ls-files", "--cached", "--"])
        {
            eprintln!(
                "sharetree: warning: git rejected the seeded index; retrying a plain checkout"
            );
            fs::remove_file(git::git_path(dest, "index")?).context("removing the seeded index")?;
            report.index_written = false;
            report.cloned = 0;
            report.verified = 0;
            report.bytes = 0;
            status = interrupt::status(&mut git).context("failed to run git reset")?;
        }

        if status.success()
            && report.index_written
            && !git::succeeds(dest, &["diff-index", "--cached", "--quiet", "HEAD", "--"])
        {
            eprintln!("sharetree: warning: index differs from HEAD after checkout; resetting");
            status = interrupt::status(&mut git).context("failed to run git reset")?;
        }
        Ok(status)
    }

    #[cfg(test)]
    mod tests {
        use super::{reusable_tree_path, reusable_windows_component, Lifecycle};

        #[test]
        fn lifecycle_accepts_creation_and_rollback_paths() {
            let phase = Lifecycle::Planned
                .advance(Lifecycle::Registered)
                .unwrap()
                .advance(Lifecycle::Populated)
                .unwrap()
                .advance(Lifecycle::Completed)
                .unwrap();
            assert_eq!(phase, Lifecycle::Completed);

            let phase = Lifecycle::Planned
                .advance(Lifecycle::Registered)
                .unwrap()
                .advance(Lifecycle::RolledBack)
                .unwrap();
            assert_eq!(phase, Lifecycle::RolledBack);
        }

        #[test]
        fn lifecycle_rejects_skipped_or_reopened_phases() {
            assert!(Lifecycle::Planned.advance(Lifecycle::Populated).is_err());
            assert!(Lifecycle::Completed.advance(Lifecycle::RolledBack).is_err());
            assert!(Lifecycle::RolledBack
                .advance(Lifecycle::Registered)
                .is_err());
        }

        #[test]
        fn clone_paths_require_normal_relative_components() {
            assert!(reusable_tree_path(b"src/sub directory/file.rs"));
            assert!(reusable_tree_path(b"src/REPO.GIT/file"));
            for path in [
                b"".as_slice(),
                b"src//file",
                b"/absolute",
                b"src/./file",
                b"src/../file",
                b"src/",
                b"src/repo/.git/config",
            ] {
                assert!(!reusable_tree_path(path), "{path:?}");
            }
        }

        #[test]
        fn windows_path_components_exclude_reserved_names() {
            assert!(reusable_windows_component(b"source.rs"));
            assert!(reusable_windows_component(b"component.rs"));
            for name in [
                b"bad:name".as_slice(),
                b"bad\\name",
                b"name.",
                b"NUL.txt",
                b"COM1",
            ] {
                assert!(!reusable_windows_component(name), "{name:?}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn splits_sharetree_and_git_options() {
        let a = parse(&os(&[
            "-b", "feat", "--from", "../main", "--warm", "-v", "--lock", "wt", "HEAD~1",
        ]))
        .unwrap();
        assert_eq!(a.forward, os(&["-b", "feat", "--lock"]));
        assert_eq!(a.git_args, os(&["-b", "feat", "--lock", "wt", "HEAD~1"]));
        assert_eq!(a.path, Some("wt".into()));
        assert_eq!(a.commitish, Some("HEAD~1".into()));
        assert!(a.warm && a.verbose);
        assert_eq!(a.from, Some(PathBuf::from("../main")));
    }

    #[test]
    fn sparse_directories_are_not_forwarded_to_git() {
        let a = parse(&os(&["--sparse", "a", "--sparse=b/c", "wt"])).unwrap();
        assert_eq!(a.sparse, os(&["a", "b/c"]));
        assert_eq!(a.git_args, os(&["wt"]));
        assert!(parse(&os(&["wt", "--sparse"])).is_err());
    }

    #[test]
    fn checkout_flag_is_never_forwarded() {
        let a = parse(&os(&["--no-checkout", "--checkout", "wt"])).unwrap();
        assert!(!a.no_checkout);
        assert!(a.forward.is_empty());
        let abbreviated = parse(&os(&["--check", "--no-check", "wt"])).unwrap();
        assert!(abbreviated.no_checkout);
        assert!(abbreviated.forward.is_empty());
    }

    #[test]
    fn a_relocated_worktree_keeps_the_lock_reason_the_user_gave() {
        for lock in ["--lo", "--loc", "--lock"] {
            let a = parse(&os(&[lock, "--reason=mine", "wt"])).unwrap();
            let moved = a.relocated(Path::new("/v/wt"), Some("sharetree volume"));
            assert_eq!(moved.git_args, os(&[lock, "--reason=mine", "/v/wt"]));
        }
        let moved = parse(&os(&["wt"]))
            .unwrap()
            .relocated(Path::new("/v/wt"), Some("why"));
        assert_eq!(moved.git_args, os(&["--lock", "--reason", "why", "/v/wt"]));
    }

    #[test]
    fn separator_and_min_size() {
        let a = parse(&os(&["--min-size=10", "--", "-weird", "main"])).unwrap();
        assert_eq!(a.min_size, 10);
        assert!(a.separator);
        assert_eq!(a.path, Some("-weird".into()));
        assert!(parse(&os(&["a", "b", "c"])).is_err());
    }
}
