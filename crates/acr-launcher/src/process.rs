//! Reusable child-process spawn/monitor helpers for launching one of
//! `acr_telemetry`'s CLI binaries (`acr_recorder.exe`, `acr_motec.exe`,
//! `acr_export.exe`, ...) without a console window popping up, and
//! streaming its stdout/stderr back into the GUI line-by-line.
//!
//! Deliberately generic — not specific to recording vs. exporting — so
//! every panel (recorder, export, track match, grip estimator, plot
//! recording, telemetry bridge) shares the same spawn/stream/wait
//! plumbing rather than re-implementing it. [`run_and_wait`]/
//! [`wait_for_output`] are the two entry points panels actually call;
//! [`spawn_hidden`]/[`stream_output`] are their building blocks, exposed
//! separately for the handful of panels (recorder, track match live,
//! telemetry bridge) that need to spawn synchronously on the UI thread
//! for immediate "failed to start" feedback before handing the child off
//! to a background thread.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;

/// Diagnostic logging that can't panic. Built with `windows_subsystem =
/// "windows"` (see `main.rs`), this app has no console attached, so
/// `eprintln!`'s `.expect("failed printing to stdout")` would abort the
/// process the first time a diagnostic line fires. Swallow the write
/// error instead — there's nowhere for the line to go, but that's not
/// worth crashing the GUI over.
pub fn log_err(msg: impl std::fmt::Display) {
    let _ = writeln!(std::io::stderr(), "{msg}");
}

/// Windows `CREATE_NO_WINDOW` process creation flag: suppresses the
/// console window that would otherwise flash up for a console
/// subprocess spawned from a GUI app. See
/// `CreateProcessW`/`STARTUPINFO` docs.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A line of output from a spawned child process, tagged by which stream
/// it came from so callers can decide how to display/filter each (e.g.
/// only stderr carries the recorder/exporter's progress lines today, but
/// both are forwarded so nothing is silently dropped).
#[derive(Debug, Clone)]
pub enum ChildOutput {
    Stdout(String),
    Stderr(String),
    /// The child process exited, with its exit code if one was available
    /// (a `None` exit status, e.g. terminated by a signal, has no
    /// portable equivalent on Windows — treated as `None` here too).
    Exited(Option<i32>),
}

/// The directory the launcher's own executable lives in — same
/// convention `acr_recorder::config::base_dir()` uses, so a binary
/// dropped next to `acr-launcher.exe` resolves the same way the
/// existing batch-file workflow expects (README already tells users to
/// keep all `acr_*.exe` together).
pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
}

/// Resolve `binary_name` (e.g. `"acr_recorder.exe"`) against [`exe_dir`].
/// Falls back to the bare name (resolved via `PATH`) if the launcher's
/// own directory can't be determined. Callers always pass the Windows name;
/// see [`platform_binary_name`] for how other platforms map it.
pub fn resolve_binary(binary_name: &str) -> PathBuf {
    let binary_name = platform_binary_name(binary_name);
    exe_dir()
        .map(|dir| dir.join(binary_name))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from(binary_name))
}

/// The folder with `timing` and `reference_tracks`, which Track Match finds
/// relative to its working directory: `exe_dir`, or for a build in `target`
/// the nearest folder above it. `exe_dir` if there is none.
pub fn data_dir(exe_dir: &Path) -> &Path {
    exe_dir
        .ancestors()
        .find(|dir| dir.join("timing").is_dir() && dir.join("reference_tracks").is_dir())
        .unwrap_or(exe_dir)
}

/// Executables carry no `.exe` suffix outside Windows, so
/// `"acr_export.exe"` becomes `"acr_export"` there. Unchanged on Windows.
pub fn platform_binary_name(binary_name: &str) -> &str {
    if cfg!(windows) {
        binary_name
    } else {
        binary_name.strip_suffix(".exe").unwrap_or(binary_name)
    }
}

/// Hand `target` (a folder, a file, an `http://` URL or a `steam://` URI) to
/// the desktop's default handler: `explorer` on Windows.
#[cfg(windows)]
pub fn open_external(target: &str) {
    let _ = Command::new("explorer").arg(target).spawn();
}

/// `xdg-open` is the equivalent of `explorer <target>` on Linux desktops.
#[cfg(not(windows))]
pub fn open_external(target: &str) {
    if let Err(e) = spawn_detached(Path::new("xdg-open"), &[target]) {
        log_err(format!("could not run xdg-open {target}: {e}"));
    }
}

/// Start a program the launcher doesn't monitor (a GUI application, a
/// file opener). It outlives the launcher; its output is discarded.
pub fn spawn_detached(program: &Path, args: &[&str]) -> std::io::Result<()> {
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    reap_in_background(child);
    Ok(())
}

/// A finished child stays a zombie on Unix until it is waited for.
#[cfg(unix)]
fn reap_in_background(mut child: Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

/// Windows needs no reaping: dropping the handle is enough.
#[cfg(not(unix))]
fn reap_in_background(_child: Child) {}

/// Spawn `binary_path` with `args`, piping stdout/stderr and suppressing
/// the console window it would otherwise create. Callers own the
/// returned [`Child`] (for e.g. checking `try_wait()` or holding it
/// alive) — pair with [`stream_output`] to read its stdout/stderr on a
/// background thread.
pub fn spawn_hidden(
    binary_path: &Path,
    args: &[&str],
) -> std::io::Result<Child> {
    spawn_hidden_in(None, binary_path, args)
}

/// [`spawn_hidden`] with `dir` as the child's working directory.
pub fn spawn_hidden_in(
    dir: Option<&Path>,
    binary_path: &Path,
    args: &[&str],
) -> std::io::Result<Child> {
    let mut command = Command::new(binary_path);
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.spawn()
}

/// Take `child`'s stdout and stderr (if present) and forward each line —
/// plus a final [`ChildOutput::Exited`] once the process ends — to
/// `sender` from a single background thread. Silently does nothing with
/// lines once the receiving end is dropped (a closed channel just ends
/// the thread early via the `let _ =` below rather than panicking).
///
/// Blocks the *spawned* thread, not the caller: this function returns
/// immediately, leaving the reading/waiting to run in the background.
pub fn stream_output(mut child: Child, sender: Sender<ChildOutput>) {
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    std::thread::spawn(move || {
        // Read stderr on its own thread (recorder/export binaries print
        // their progress there — see src/main.rs's eprintln! calls, e.g.
        // "Recording to: ...", "Waiting for ACC shared memory...",
        // "Done. Recorded N samples...") while stdout is read inline
        // below, so neither pipe can back up and stall the child.
        let stderr_sender = sender.clone();
        let stderr_thread = stderr.map(|stderr| {
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if stderr_sender.send(ChildOutput::Stderr(line)).is_err() {
                        return;
                    }
                }
            })
        });

        if let Some(stdout) = stdout {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(ChildOutput::Stdout(line)).is_err() {
                    break;
                }
            }
        }

        if let Some(t) = stderr_thread {
            let _ = t.join();
        }

        let exit_code = child.wait().ok().and_then(|status| status.code());
        let _ = sender.send(ChildOutput::Exited(exit_code));
    });
}

/// Whether a process named `image_name` (e.g. `"acr.exe"`) currently
/// appears in a process snapshot. Used for the Status tab's "Launch AC
/// Rally" button instead of the ACC-shared-memory poll — overlay tools
/// like SimHub keep the ACC-shaped shared memory segments
/// (`Local\acpmf_physics` etc.) alive on their own, so shared-memory
/// presence alone doesn't mean the game's own process is actually up.
///
/// Walks a `CreateToolhelp32Snapshot` process list in-process rather than
/// spawning `tasklist.exe` — this runs once a second for the launcher's
/// whole lifetime (see `main.rs`'s `spawn_status_poll`), and shelling out
/// to a fresh process every second is unnecessary process-creation
/// overhead for what's a simple name lookup.
#[cfg(windows)]
pub fn is_process_running(image_name: &str) -> bool {
    use std::ffi::CStr;
    use winapi::um::handleapi::{CloseHandle, INVALID_HANDLE_VALUE};
    use winapi::um::tlhelp32::{
        CreateToolhelp32Snapshot, Process32First, Process32Next, PROCESSENTRY32,
        TH32CS_SNAPPROCESS,
    };

    // SAFETY: `CreateToolhelp32Snapshot`/`Process32First`/`Process32Next`
    // are called per their documented contract — the snapshot handle is
    // checked against `INVALID_HANDLE_VALUE` before use and always closed
    // on every return path, and `entry` is a plain `#[repr(C)]` struct
    // zero-initialized before being handed to the Win32 calls that fill it in.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }

        let mut entry: PROCESSENTRY32 = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32>() as u32;

        let mut found = false;
        if Process32First(snapshot, &mut entry) != 0 {
            loop {
                let name = CStr::from_ptr(entry.szExeFile.as_ptr())
                    .to_string_lossy();
                if name.eq_ignore_ascii_case(image_name) {
                    found = true;
                    break;
                }
                if Process32Next(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }

        CloseHandle(snapshot);
        found
    }
}

/// Linux equivalent of the snapshot walk above: scan `/proc`. The game runs
/// under Proton there, where Wine sets the process name to the Windows image
/// name and passes a Windows-style path as the first argument.
#[cfg(not(windows))]
pub fn is_process_running(image_name: &str) -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    entries.flatten().any(|entry| {
        let is_pid = entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
        if !is_pid {
            return false;
        }
        let dir = entry.path();
        let comm = std::fs::read_to_string(dir.join("comm")).unwrap_or_default();
        let cmdline = std::fs::read(dir.join("cmdline")).unwrap_or_default();
        proc_entry_matches(&comm, &cmdline, image_name)
    })
}

/// Whether one `/proc/<pid>` entry is `image_name`, by its `comm` (which the
/// kernel cuts to 15 bytes) or by the file name of its first argument.
#[cfg(not(windows))]
fn proc_entry_matches(comm: &str, cmdline: &[u8], image_name: &str) -> bool {
    if comm.trim_end().eq_ignore_ascii_case(image_name) {
        return true;
    }
    let argv0 = cmdline.split(|&b| b == 0).next().unwrap_or_default();
    let argv0 = String::from_utf8_lossy(argv0);
    argv0
        .rsplit(['/', '\\'])
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case(image_name))
}

/// The outcome of a child process run to completion via [`wait_for_output`]
/// / [`run_and_wait`]: its exit code (if any) and the last output line
/// seen on either stream, for building the "X exited with code N. Last
/// output: ..." messages every fire-and-forget panel used to hand-roll.
#[derive(Debug, Clone)]
pub struct RunResult {
    pub exit_code: Option<i32>,
    pub last_line: String,
}

impl RunResult {
    pub fn succeeded(&self) -> bool {
        self.exit_code == Some(0)
    }

    /// `"{program} exited with code N. Last output: ..."`, or "exited
    /// abnormally" if no exit code was available (see [`ChildOutput::Exited`]).
    pub fn failure_message(&self, program: &str) -> String {
        match self.exit_code {
            Some(code) => format!(
                "{program} exited with code {code}. Last output: {}",
                self.last_line
            ),
            None => format!("{program} exited abnormally. Last output: {}", self.last_line),
        }
    }
}

/// Stream `child`'s output to completion on the calling thread, invoking
/// `on_line(is_stderr, line)` for each line as it arrives and returning
/// once the process exits. Blocks the caller — every current caller
/// already runs this from its own background thread (see
/// `recorder_panel::start_recording` for the "spawn synchronously on the
/// UI thread, then hand the child to a background thread" shape this is
/// meant for).
pub fn wait_for_output(child: Child, mut on_line: impl FnMut(bool, &str)) -> RunResult {
    let (tx, rx) = std::sync::mpsc::channel();
    stream_output(child, tx);

    let mut exit_code = None;
    let mut last_line = String::new();
    for msg in rx {
        match msg {
            ChildOutput::Stdout(line) => {
                last_line = line.clone();
                on_line(false, &line);
            }
            ChildOutput::Stderr(line) => {
                last_line = line.clone();
                on_line(true, &line);
            }
            ChildOutput::Exited(code) => exit_code = code,
        }
    }
    RunResult { exit_code, last_line }
}

/// [`spawn_hidden`] + [`wait_for_output`] in one call, for the
/// fire-and-forget panels (export, track match offline, grip estimator,
/// plot recording) that spawn from inside a background thread already and
/// so don't need the two steps split apart for synchronous "failed to
/// launch" feedback.
pub fn run_and_wait(
    binary: &Path,
    args: &[&str],
    on_line: impl FnMut(bool, &str),
) -> std::io::Result<RunResult> {
    let child = spawn_hidden(binary, args)?;
    Ok(wait_for_output(child, on_line))
}

/// Append `$line` to a Slint text property, prefixing it with a newline
/// unless the property is currently empty — the "get, push newline if
/// nonempty, push line, set" dance every panel's log/results property
/// needs. A macro rather than a function since Slint's generated
/// getters/setters (`get_export_log`/`set_export_log`, etc.) are distinct
/// methods per property with no common trait to write one function against.
#[macro_export]
macro_rules! append_line {
    ($window:expr, $get:ident, $set:ident, $line:expr) => {{
        let mut text = $window.$get().to_string();
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str($line);
        $window.$set(text.into());
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_is_beside_the_programs_or_above_a_build() {
        let root = std::env::temp_dir().join(format!("acr_data_dir_{}", std::process::id()));
        let build = root.join("target").join("release");
        std::fs::create_dir_all(&build).unwrap();
        assert_eq!(data_dir(&build), build);

        for dir in ["timing", "reference_tracks"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        assert_eq!(data_dir(&build), root);
        // An empty `timing` beside the programs is not the data.
        std::fs::create_dir_all(build.join("timing")).unwrap();
        assert_eq!(data_dir(&build), root);
        std::fs::create_dir_all(build.join("reference_tracks")).unwrap();
        assert_eq!(data_dir(&build), build);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn binary_names_follow_the_platform() {
        let expected = if cfg!(windows) { "acr_export.exe" } else { "acr_export" };
        assert_eq!(platform_binary_name("acr_export.exe"), expected);
    }

    #[cfg(not(windows))]
    #[test]
    fn proc_entries_match_by_comm_or_first_argument() {
        assert!(proc_entry_matches("acr.exe\n", b"", "acr.exe"));
        assert!(proc_entry_matches("ACR.exe\n", b"", "acr.exe"));
        assert!(proc_entry_matches(
            "Main Thread\n",
            b"Z:\\games\\Assetto Corsa Rally\\acr.exe\0-foo\0",
            "acr.exe"
        ));
        assert!(proc_entry_matches("x\n", b"/opt/acr.exe\0", "acr.exe"));
        // Only a mention in a later argument, or a longer name, is not a match.
        assert!(!proc_entry_matches("grep\n", b"grep\0acr.exe\0", "acr.exe"));
        assert!(!proc_entry_matches("acr_export\n", b"./notacr.exe\0", "acr.exe"));
    }

    #[cfg(unix)]
    #[test]
    fn run_and_wait_reports_lines_and_exit_code() {
        let mut lines = Vec::new();
        let result = run_and_wait(
            Path::new("sh"),
            &["-c", "echo out; echo err >&2; exit 3"],
            |is_stderr, line| lines.push((is_stderr, line.to_string())),
        )
        .unwrap();
        lines.sort();
        assert_eq!(lines, vec![(false, "out".to_string()), (true, "err".to_string())]);
        assert_eq!(result.exit_code, Some(3));
        assert!(!result.succeeded());
    }

    #[cfg(unix)]
    #[test]
    fn children_get_no_stdin_to_block_on() {
        let result = run_and_wait(Path::new("sh"), &["-c", "read x; echo done"], |_, _| {}).unwrap();
        assert_eq!(result.last_line, "done");
    }
}
