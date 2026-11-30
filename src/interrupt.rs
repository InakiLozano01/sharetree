use std::fmt;
use std::io;
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::SeqCst};
use std::time::Duration;

#[derive(Debug)]
pub struct Interrupted(pub i32);

impl fmt::Display for Interrupted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("interrupted")
    }
}

impl std::error::Error for Interrupted {}

static SIGNAL: AtomicI32 = AtomicI32::new(0);
static COMMITTED: AtomicBool = AtomicBool::new(false);

fn exit_code() -> Option<i32> {
    match SIGNAL.load(SeqCst) {
        0 => None,
        sig => Some(128 + sig),
    }
}

pub fn pending() -> bool {
    exit_code().is_some()
}

pub fn check() -> Result<(), Interrupted> {
    exit_code().map_or(Ok(()), |code| Err(Interrupted(code)))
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
    use std::sync::atomic::{AtomicI32, Ordering::SeqCst};
    use std::sync::Once;

    use super::{exit_code, COMMITTED, SIGNAL};

    const SIGNALS: [c_int; 5] = [
        libc::SIGINT,
        libc::SIGTERM,
        libc::SIGHUP,
        libc::SIGQUIT,
        libc::SIGPIPE,
    ];

    static CHILD: AtomicI32 = AtomicI32::new(0);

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

#[cfg(windows)]
mod imp {
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::process::{Command, ExitStatus};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::sync::Once;

    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Console::{
        SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT,
    };
    use windows_sys::Win32::System::Threading::{ExitProcess, TerminateProcess};

    use super::{exit_code, COMMITTED, SIGNAL};

    const SIGINT: i32 = 2;
    const SIGBREAK: i32 = 21;

    static CHILD: AtomicUsize = AtomicUsize::new(0);

    fn stop_child() {
        let child = CHILD.load(SeqCst);
        if child != 0 {
            unsafe { TerminateProcess(child as HANDLE, 1) };
        }
    }

    extern "system" fn on_event(event: u32) -> BOOL {
        let sig = match event {
            CTRL_C_EVENT => SIGINT,
            CTRL_BREAK_EVENT => SIGBREAK,
            _ => return 0,
        };
        let first = SIGNAL.compare_exchange(0, sig, SeqCst, SeqCst).is_ok();
        stop_child();
        if !first || COMMITTED.load(SeqCst) {
            unsafe { ExitProcess(128 + sig as u32) };
        }
        1
    }

    pub fn begin() {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| {
            unsafe { SetConsoleCtrlHandler(Some(on_event), 1) };
        });
        COMMITTED.store(false, SeqCst);
    }

    pub fn commit() {
        COMMITTED.store(true, SeqCst);
        if let Some(code) = exit_code() {
            unsafe { ExitProcess(code as u32) };
        }
    }

    pub fn status(cmd: &mut Command) -> io::Result<ExitStatus> {
        let mut child = cmd.spawn()?;
        CHILD.store(child.as_raw_handle() as usize, SeqCst);
        if SIGNAL.load(SeqCst) != 0 {
            stop_child();
        }
        let status = child.wait();
        CHILD.store(0, SeqCst);
        status
    }
}
