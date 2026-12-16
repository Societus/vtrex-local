//! `vtrex stop` + the serve pid file — remote-bind card step 5 (unix only).
//!
//! The contract (card step 5 / plan §steps.5): `serve` writes
//! `<data_dir>/vtrex.pid` after a successful bind (its own pid); `stop`
//! reads that file, verifies the process exists and is a vtrex (arg0
//! basename check over /proc cmdline), sends SIGTERM, waits briefly, and
//! removes the file. Stale-pid honesty: a gone pid or a pid that is not
//! a vtrex is reported and the command exits nonzero WITHOUT signaling
//! anything — a recycled pid must never be killed on our behalf.
//!
//! Windows has no /proc and this card ships no Windows story: the whole
//! module is `#[cfg(unix)]` (docs point at the platform's service
//! manager instead).

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

/// The pid file lives beside config.toml in the data dir — the same
/// resolution `serve` uses (`config::data_dir()`, spec §10).
const PID_FILE_NAME: &str = "vtrex.pid";

/// How long `stop` waits after SIGTERM for the process to disappear.
const STOP_WAIT: Duration = Duration::from_secs(3);

/// Poll cadence for the exit wait (cheap: one /proc stat per tick).
const WAIT_POLL: Duration = Duration::from_millis(50);

/// Every way `vtrex stop` can fail, each with its honest message. The
/// kill paths (ProcessGone, NotVtrex) are specifically "nothing was
/// signaled" outcomes: the caller turns them into a nonzero exit and a
/// plain statement that no signal was sent.
#[derive(Debug)]
pub(crate) enum StopError {
    /// `<data_dir>/vtrex.pid` does not exist — serve never wrote it.
    NoPidFile(PathBuf),
    /// The file exists but its content is not a pid.
    CorruptPidFile { path: PathBuf, content: String },
    /// The pid from the file is not running (stale file). Safe to clean.
    ProcessGone(u32),
    /// The pid is alive but is not a vtrex (pid reuse). Never signaled.
    NotVtrex { pid: u32, cmdline: String },
    /// kill(2) itself failed for the verified vtrex pid.
    SignalFailed { pid: u32, source: String },
    /// SIGTERM was delivered to the verified vtrex but it is still
    /// running after the wait budget (the pid file is kept: it is still
    /// the only handle to that process).
    DidNotExit { pid: u32, waited: Duration },
}

impl StopError {
    /// The honest one-line report (never a bare number, always what
    /// happened and whether anything was signaled).
    fn message(&self) -> String {
        match self {
            StopError::NoPidFile(path) => format!(
                "no pid file at {} — is the daemon running? (vtrex serve writes it after a successful bind)",
                path.display()
            ),
            StopError::CorruptPidFile { path, content } => {
                let mut head = content.chars().take(40).collect::<String>();
                if content.chars().count() > 40 {
                    head.push('…');
                }
                format!(
                    "pid file {} is not a pid (content: {head:?}) — remove or fix it by hand; nothing was signaled",
                    path.display()
                )
            }
            StopError::ProcessGone(pid) => format!(
                "pid {pid} from the pid file is not running (stale pid file) — the file was removed and nothing was signaled"
            ),
            StopError::NotVtrex { pid, cmdline } => format!(
                "pid {pid} is running but is not vtrex ({cmdline:?}) — a recycled pid; nothing was signaled and the stale pid file was removed"
            ),
            StopError::SignalFailed { pid, source } => {
                format!("could not signal pid {pid}: {source} — the pid file was kept")
            }
            StopError::DidNotExit { pid, waited } => format!(
                "signaled pid {pid} but it is still running after {}s — the pid file was kept",
                waited.as_secs()
            ),
        }
    }
}

impl fmt::Display for StopError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

/// `<data_dir>/vtrex.pid`.
pub(crate) fn pid_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(PID_FILE_NAME)
}

/// Write `pid` to the pid file (creating the data dir if needed). Called
/// by `serve` right after a successful bind.
pub(crate) fn write_pid_file(path: &Path, pid: u32) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, format!("{pid}\n"))
}

/// Read a pid back. Whitespace-tolerant; anything unparsable as u32 is a
/// CorruptPidFile (empty included — never guess a pid).
pub(crate) fn read_pid_file(path: &Path) -> Result<u32, StopError> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(StopError::NoPidFile(path.to_path_buf()));
        }
        Err(error) => {
            return Err(StopError::CorruptPidFile {
                path: path.to_path_buf(),
                content: error.to_string(),
            });
        }
    };
    let trimmed = content.trim();
    match trimmed.parse::<u32>() {
        Ok(pid) => Ok(pid),
        Err(_) => Err(StopError::CorruptPidFile {
            path: path.to_path_buf(),
            content: trimmed.to_string(),
        }),
    }
}

/// /proc/<pid>/cmdline, NUL arguments joined with spaces. `None` when the
/// process does not exist or carries no cmdline (zombie, kernel thread):
/// in both cases there is nothing verifiable to signal.
pub(crate) fn process_cmdline(pid: u32) -> Option<String> {
    let raw = std::fs::read_to_string(format!("/proc/{pid}/cmdline")).ok()?;
    if raw.is_empty() {
        return None;
    }
    Some(raw.replace('\0', " "))
}

/// Is this cmdline a vtrex? The check is arg0's file name only ("vtrex"
/// or the hashed test binary "vtrex-…"): a process whose ARGUMENTS
/// mention vtrex (a pager or editor holding a vtrex path open) is not a
/// vtrex and must never be signaled on the pid file's word alone.
pub(crate) fn cmdline_is_vtrex(cmdline: &str) -> bool {
    let arg0 = match cmdline.split(' ').next() {
        Some(arg0) if !arg0.is_empty() => arg0,
        _ => return false,
    };
    let name = arg0.rsplit('/').next().unwrap_or(arg0);
    name == "vtrex" || name.starts_with("vtrex-")
}

/// The pid-file verify gate: Ok(cmdline) only for a live vtrex.
pub(crate) fn verify_vtrex_pid(pid: u32) -> Result<String, StopError> {
    match process_cmdline(pid) {
        None => Err(StopError::ProcessGone(pid)),
        Some(cmdline) if !cmdline_is_vtrex(&cmdline) => Err(StopError::NotVtrex { pid, cmdline }),
        Some(cmdline) => Ok(cmdline),
    }
}

// The signal seam. `kill(2)` only: std has no kill, libc is not on the
// crate allowlist (card constraint 2), and std already links libc on
// unix targets — a two-line extern binding adds no dependency. SIGTERM
// (15) is the polite default the card names; it lets axum/tokio unwind.
extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

const SIGTERM: i32 = 15;

/// Send SIGTERM to `pid`. The raw primitive — callers verify the pid
/// FIRST (`verify_vtrex_pid`); this function does no checking of its own.
pub(crate) fn signal_term(pid: u32) -> io::Result<()> {
    // SAFETY: kill(2) takes two ints and only signals the given pid; the
    // pid was verified to be a live vtrex by the caller.
    let rc = unsafe { kill(pid as i32, SIGTERM) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Poll until `pid` has no live /proc cmdline (exited or reaped), or the
/// budget runs out. A zombie (terminated, unreaped) reads as an empty
/// cmdline, which counts as exited — the process is gone either way.
pub(crate) fn wait_for_exit(pid: u32, budget: Duration) -> bool {
    let deadline = Instant::now() + budget;
    loop {
        if process_cmdline(pid).is_none() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(WAIT_POLL);
    }
}

/// Best-effort pid-file removal (a failure to remove a now-stale file is
/// reported by the next stop as stale — honesty survives either way).
fn remove_pid_file(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// The stop flow with the send and wait seams injected. Real callers pass
/// [`signal_term`] and [`wait_for_exit`]; tests pass recorders so the
/// full flow (read → verify → signal → wait → clean) is exercised
/// without signaling anything for real.
///
/// Guarantee: `send` is called ONLY after `verify_vtrex_pid` accepted the
/// pid. A stale or recycled pid can never reach it.
pub(crate) fn run_stop(
    pid_path: &Path,
    send: &dyn Fn(u32) -> io::Result<()>,
    wait: &dyn Fn(u32) -> bool,
) -> Result<u32, StopError> {
    let pid = read_pid_file(pid_path)?;
    if let Err(error) = verify_vtrex_pid(pid) {
        // The pid is provably not a live vtrex (gone, or recycled by
        // another program): the file's content is wrong either way, so
        // the stale file is cleaned up — while the refusal itself still
        // exits nonzero and nothing is signaled.
        if matches!(
            error,
            StopError::ProcessGone(_) | StopError::NotVtrex { .. }
        ) {
            remove_pid_file(pid_path);
        }
        return Err(error);
    }
    send(pid).map_err(|source| StopError::SignalFailed {
        pid,
        source: source.to_string(),
    })?;
    if wait(pid) {
        remove_pid_file(pid_path);
        Ok(pid)
    } else {
        Err(StopError::DidNotExit {
            pid,
            waited: STOP_WAIT,
        })
    }
}

/// The real seams.
fn live_send(pid: u32) -> io::Result<()> {
    signal_term(pid)
}

fn live_wait(pid: u32) -> bool {
    wait_for_exit(pid, STOP_WAIT)
}

/// `vtrex stop` — read → verify → SIGTERM → wait → clean. Exits nonzero
/// on every honest-refusal path (missing/corrupt/stale/recycled pid,
/// signal failure, no exit inside the budget).
pub(crate) fn stop_command(args: &[String]) -> ExitCode {
    if !args.is_empty() {
        eprintln!("vtrex stop takes no arguments (got: {})", args.join(" "));
        return ExitCode::FAILURE;
    }
    let data_dir = match crate::config::data_dir() {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("vtrex: data dir resolution failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let pid_path = pid_file_path(&data_dir);
    match run_stop(&pid_path, &live_send, &live_wait) {
        Ok(pid) => {
            println!("vtrex stop: signaled pid {pid}, it exited, pid file removed");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("vtrex stop: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unique-per-test temp dir (parallel-safe; cleaned at test end).
    fn tempdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vtrex-stop-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tempdir create");
        dir
    }

    /// A live child whose cmdline is NOT vtrex (for the refusal test).
    /// Spawns `sleep 60` and waits until its /proc cmdline actually says
    /// sleep: between spawn() and exec() the child's cmdline is briefly
    /// empty (or the parent's), and verify must judge the EXECED process.
    fn spawn_sleeper() -> std::process::Child {
        let child = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("spawn sleep child");
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match process_cmdline(child.id()) {
                Some(cmdline) if cmdline.contains("sleep") => return child,
                _ if Instant::now() >= deadline => {
                    panic!("sleeper cmdline never became readable (exec race)");
                }
                _ => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    #[test]
    fn pid_file_path_joins_the_data_dir() {
        assert_eq!(
            pid_file_path(Path::new("/home/u/.local/share/fmv")),
            Path::new("/home/u/.local/share/fmv/vtrex.pid")
        );
    }

    #[test]
    fn write_then_read_round_trips_the_pid() {
        let dir = tempdir("roundtrip");
        let path = pid_file_path(&dir);
        write_pid_file(&path, 4242).expect("write pid file");
        assert_eq!(read_pid_file(&path).expect("read pid file"), 4242);
        assert_eq!(
            std::fs::read_to_string(&path).expect("raw content"),
            "4242\n",
            "exactly the pid and a newline"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_creates_a_missing_data_dir() {
        let dir = tempdir("mkdir");
        let path = pid_file_path(&dir.join("nested/data"));
        write_pid_file(&path, 7).expect("write into missing dirs");
        assert_eq!(read_pid_file(&path).expect("read back"), 7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_pid_file_is_its_own_error() {
        let dir = tempdir("missing");
        let error = read_pid_file(&pid_file_path(&dir)).expect_err("missing file");
        assert!(
            matches!(error, StopError::NoPidFile(_)),
            "honest variant: {error}"
        );
        assert!(error.to_string().contains("no pid file"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_pid_file_is_reported_not_guessed() {
        let dir = tempdir("corrupt");
        let path = pid_file_path(&dir);
        for junk in ["not-a-pid", "", "-1", "99999999999999999999"] {
            std::fs::write(&path, junk).expect("write junk");
            let error = read_pid_file(&path).expect_err("junk content must fail");
            assert!(
                matches!(error, StopError::CorruptPidFile { .. }),
                "junk {junk:?}: {error}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cmdline_is_vtrex_checks_arg0_only() {
        // arg0 forms the real binary takes.
        assert!(cmdline_is_vtrex("/usr/bin/vtrex serve"));
        assert!(cmdline_is_vtrex("vtrex serve"));
        assert!(cmdline_is_vtrex("target/debug/vtrex serve"));
        assert!(cmdline_is_vtrex("/tmp/vtrex-9f31a2 serve"), "hashed binary");
        // Not a vtrex: an unrelated arg0, and a vtrex PATH that is only
        // an argument (a pager holding the file open must not match).
        assert!(!cmdline_is_vtrex("sleep 60"));
        assert!(!cmdline_is_vtrex("/usr/bin/less /data/md/vtrex"));
        assert!(!cmdline_is_vtrex("grep vtrex /tmp/notes"));
        assert!(!cmdline_is_vtrex(""));
    }

    #[test]
    fn process_cmdline_reads_this_test_process() {
        let own = std::process::id();
        let cmdline = process_cmdline(own).expect("own /proc cmdline must exist");
        assert!(
            cmdline_is_vtrex(&cmdline),
            "the test binary is a vtrex-named process: {cmdline}"
        );
        assert_eq!(process_cmdline(0), None, "pid 0 has no readable cmdline");
        verify_vtrex_pid(own).expect("own pid verifies as vtrex");
    }

    #[test]
    fn stale_pid_reports_gone_without_signaling() {
        let dir = tempdir("stale");
        let path = pid_file_path(&dir);
        // A pid that is definitely gone: a child that already exited and
        // was reaped.
        let mut child = std::process::Command::new("true")
            .spawn()
            .expect("spawn true child");
        let dead_pid = child.id();
        assert!(child.wait().expect("reap").success());
        write_pid_file(&path, dead_pid).expect("write stale pid");

        let sent = std::cell::RefCell::new(Vec::new());
        let send = |pid: u32| {
            sent.borrow_mut().push(pid);
            Ok(())
        };
        let wait = |_pid: u32| panic!("wait must not run for a stale pid");
        let error = run_stop(&path, &send, &wait).expect_err("stale pid must fail");
        assert!(
            matches!(error, StopError::ProcessGone(_)),
            "honest: {error}"
        );
        assert!(
            sent.borrow().is_empty(),
            "NOTHING may be signaled for a stale pid: {:?}",
            sent.borrow()
        );
        assert!(!path.exists(), "stale pid file is cleaned up");
        assert!(error.to_string().contains("stale pid file"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recycled_pid_refuses_to_signal_a_non_vtrex() {
        let dir = tempdir("notvtrex");
        let path = pid_file_path(&dir);
        let mut child = spawn_sleeper();
        let pid = child.id();
        write_pid_file(&path, pid).expect("write recycled pid");

        let sent = std::cell::RefCell::new(Vec::new());
        let send = |pid: u32| {
            sent.borrow_mut().push(pid);
            Ok(())
        };
        let wait = |_pid: u32| panic!("wait must not run for a non-vtrex pid");
        let error = run_stop(&path, &send, &wait).expect_err("non-vtrex must fail");
        match error {
            StopError::NotVtrex {
                pid: reported,
                cmdline,
            } => {
                assert_eq!(reported, pid);
                assert!(
                    cmdline.contains("sleep"),
                    "the refusal names what it found: {cmdline}"
                );
            }
            other => panic!("expected NotVtrex, got: {other}"),
        }
        assert!(
            sent.borrow().is_empty(),
            "the live non-vtrex child must NOT be signaled"
        );
        assert!(!path.exists(), "the stale pid file is removed");
        child.kill().expect("cleanup sleeper");
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn happy_path_signals_via_the_seam_and_cleans_up() {
        let dir = tempdir("happy");
        let path = pid_file_path(&dir);
        // This test process IS a live vtrex-named process (see
        // process_cmdline_reads_this_test_process), and the send seam
        // below records instead of signals — so using our own pid is
        // safe while exercising the full flow.
        let own = std::process::id();
        write_pid_file(&path, own).expect("write own pid");

        let sent = std::cell::RefCell::new(Vec::new());
        let send = |pid: u32| {
            sent.borrow_mut().push(pid);
            Ok(())
        };
        let wait = |_pid: u32| true;
        let stopped = run_stop(&path, &send, &wait).expect("happy path");
        assert_eq!(stopped, own);
        assert_eq!(sent.borrow().as_slice(), &[own], "exactly one signal");
        assert!(!path.exists(), "the pid file is removed after exit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn signal_failure_keeps_the_pid_file() {
        let dir = tempdir("sigfail");
        let path = pid_file_path(&dir);
        write_pid_file(&path, std::process::id()).expect("write own pid");
        let send = |_pid: u32| Err(io::Error::other("fixture kill failure"));
        let wait_called = std::cell::Cell::new(false);
        let wait = |_pid: u32| {
            wait_called.set(true);
            true
        };
        let error = run_stop(&path, &send, &wait).expect_err("send failure must fail");
        assert!(
            matches!(error, StopError::SignalFailed { .. }),
            "honest: {error}"
        );
        assert!(!wait_called.get(), "no wait after a failed send");
        assert!(path.exists(), "the pid file survives a failed signal");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn did_not_exit_keeps_the_pid_file_and_says_so() {
        let dir = tempdir("noexit");
        let path = pid_file_path(&dir);
        write_pid_file(&path, std::process::id()).expect("write own pid");
        let send = |_pid: u32| Ok(());
        let wait = |_pid: u32| false;
        let error = run_stop(&path, &send, &wait).expect_err("no exit must fail");
        match error {
            StopError::DidNotExit { pid, waited } => {
                assert_eq!(pid, std::process::id());
                assert_eq!(waited, STOP_WAIT);
            }
            other => panic!("expected DidNotExit, got: {other}"),
        }
        assert!(error.to_string().contains("still running"));
        assert!(path.exists(), "the pid file is kept: it is the only handle");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn real_sigterm_ends_a_live_child() {
        // The one REAL signal in the suite: our own sleeper child.
        // signal_term is the raw primitive (no verify), so signaling a
        // non-vtrex child here is fine and proves the extern binding
        // actually delivers SIGTERM.
        let mut child = spawn_sleeper();
        let pid = child.id();
        signal_term(pid).expect("SIGTERM delivery");
        assert!(
            wait_for_exit(pid, std::time::Duration::from_secs(5)),
            "the signaled child must exit well inside 5s"
        );
        let status = child.wait().expect("reap");
        assert!(
            !status.success(),
            "SIGTERM default action terminates (nonzero exit)"
        );
    }

    #[test]
    fn wait_for_exit_times_out_on_a_live_process() {
        assert!(
            !wait_for_exit(std::process::id(), std::time::Duration::from_millis(150)),
            "this test process is alive"
        );
        let mut child = std::process::Command::new("true")
            .spawn()
            .expect("spawn true child");
        let pid = child.id();
        child.wait().expect("reap");
        assert!(wait_for_exit(pid, std::time::Duration::from_secs(1)));
    }
}
