use std::fmt;
use std::io;
use std::process::{Command, ExitStatus};
use std::time::Duration;

#[derive(Debug)]
pub struct Interrupted(pub i32);

impl fmt::Display for Interrupted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("interrupted")
    }
}

impl std::error::Error for Interrupted {}

pub fn pending() -> bool {
    imp::exit_code().is_some()
}

pub fn check() -> Result<(), Interrupted> {
    imp::exit_code().map_or(Ok(()), |code| Err(Interrupted(code)))
}

pub use imp::{begin, commit};

pub fn status(cmd: &mut Command) -> io::Result<ExitStatus> {
    imp::status(cmd)
}

pub fn pause(phase: &str) {
    if std::env::var_os("SHARETREE_TEST_PAUSE").is_some_and(|p| p == phase) {
        eprintln!("sharetree: paused at {phase}");
        while !pending() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(unix)]
mod imp {
    use std::io;
    use std::os::raw::c_int;
    use std::process::{Command, ExitStatus};
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::SeqCst};
    use std::sync::Once;

    const SIGNALS: [c_int; 5] = [
        libc::SIGINT,
        libc::SIGTERM,
        libc::SIGHUP,
        libc::SIGQUIT,
        libc::SIGPIPE,
    ];

    static SIGNAL: AtomicI32 = AtomicI32::new(0);
    static CHILD: AtomicI32 = AtomicI32::new(0);
    static COMMITTED: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_signal(sig: c_int) {
        let first = SIGNAL.compare_exchange(0, sig, SeqCst, SeqCst).is_ok();
        let child = CHILD.load(SeqCst);
        if child > 0 {
            unsafe { libc::kill(child, libc::SIGTERM) };
        }
        if !first || COMMITTED.load(SeqCst) {
            unsafe { libc::_exit(128 + sig) };
        }
    }

    pub fn begin() {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| {
            for sig in SIGNALS {
                unsafe { libc::signal(sig, on_signal as *const () as libc::sighandler_t) };
            }
        });
        COMMITTED.store(false, SeqCst);
    }

    pub fn commit() {
        COMMITTED.store(true, SeqCst);
        if let Some(code) = exit_code() {
            unsafe { libc::_exit(code) };
        }
    }

    pub fn exit_code() -> Option<i32> {
        match SIGNAL.load(SeqCst) {
            0 => None,
            sig => Some(128 + sig),
        }
    }

    pub fn status(cmd: &mut Command) -> io::Result<ExitStatus> {
        let mut child = cmd.spawn()?;
        let pid = child.id() as i32;
        CHILD.store(pid, SeqCst);
        if SIGNAL.load(SeqCst) != 0 {
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
        loop {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let done = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOWAIT,
                )
            };
            if done == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                break;
            }
        }
        CHILD.store(0, SeqCst);
        child.wait()
    }
}

#[cfg(not(unix))]
mod imp {
    use std::io;
    use std::process::{Command, ExitStatus};

    pub fn begin() {}

    pub fn commit() {}

    pub fn exit_code() -> Option<i32> {
        None
    }

    pub fn status(cmd: &mut Command) -> io::Result<ExitStatus> {
        cmd.status()
    }
}
