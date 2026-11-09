//! Crash reports (#191). Release builds abort on a panic (`panic = "abort"`), so destructors
//! never run and the buffered log lines are lost with the process. The panic hook below runs
//! before the abort and appends a report to `crash.log` in the data dir with a plain file
//! write, not through tracing. The next start shows a toast pointing at it. Nothing is
//! uploaded.
//!
//! Native crashes (GPU drivers, C code) bypass the hook.

use std::backtrace::Backtrace;
use std::io::Write as _;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// File name of the crash log in the data dir.
pub const FILE: &str = "crash.log";
/// Past this size the log starts over with the newest report, so it cannot grow forever.
const MAX_BYTES: u64 = 512 * 1024;

/// Where the crash log lives.
pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

/// Install the panic hook. Call it first thing in `main`, once the data dir exists. The
/// default hook still runs afterwards (stderr, for terminal and debug runs).
pub fn install(data_dir: &Path) {
    let file = path(data_dir);
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let report = report_for(info);
        append(&file, &report);
        tracing::error!("panic: {}", first_line(&report));
        default_hook(info);
    }));
}

/// The modification time (Unix seconds) of a crash log newer than `seen`, if there is one.
pub fn unseen(data_dir: &Path, seen: u64) -> Option<u64> {
    let modified = std::fs::metadata(path(data_dir)).ok()?.modified().ok()?;
    let secs = modified.duration_since(UNIX_EPOCH).ok()?.as_secs();
    (secs > seen).then_some(secs)
}

fn report_for(info: &PanicHookInfo<'_>) -> String {
    let message = if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "(no message)".to_owned()
    };
    let thread = std::thread::current();
    format_report(&Report {
        time: chrono::Local::now().to_rfc3339(),
        version: env!("CARGO_PKG_VERSION"),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        thread: thread.name().unwrap_or("unnamed"),
        message: &message,
        location: info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())),
        anchor: install as fn(&Path) as usize,
        backtrace: &Backtrace::force_capture().to_string(),
    })
}

/// Everything a report records.
struct Report<'a> {
    time: String,
    version: &'a str,
    os: &'a str,
    arch: &'a str,
    thread: &'a str,
    message: &'a str,
    location: Option<String>,
    /// Runtime address of [`install`]. Release binaries carry no symbols, so the backtrace is
    /// raw addresses; this anchor and the release's symbol file (kept as a workflow artifact)
    /// give the load offset needed to symbolize them.
    anchor: usize,
    backtrace: &'a str,
}

fn format_report(r: &Report<'_>) -> String {
    format!(
        "=== Seiton {version} crashed at {time}\n\
         panic: {message}\n\
         at: {location}\n\
         thread: {thread}\n\
         os: {os} {arch}\n\
         anchor: crash::install = {anchor:#x}\n\
         backtrace:\n{backtrace}\n",
        version = r.version,
        time = r.time,
        message = r.message,
        location = r.location.as_deref().unwrap_or("unknown"),
        thread = r.thread,
        os = r.os,
        arch = r.arch,
        anchor = r.anchor,
        backtrace = r.backtrace.trim_end(),
    )
}

fn first_line(report: &str) -> &str {
    report.lines().nth(1).unwrap_or(report)
}

/// Append `report`, starting the file over when it got too big. Errors are ignored: the
/// process is about to abort and there is nowhere left to report them.
fn append(file: &Path, report: &str) {
    let too_big = std::fs::metadata(file).is_ok_and(|m| m.len() > MAX_BYTES);
    let mut options = std::fs::OpenOptions::new();
    options.create(true);
    if too_big {
        options.write(true).truncate(true);
    } else {
        options.append(true);
    }
    if let Ok(mut f) = options.open(file) {
        let _ = f.write_all(report.as_bytes());
        let _ = f.write_all(b"\n");
        let _ = f.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> String {
        format_report(&Report {
            time: "2026-11-08T14:00:00+01:00".into(),
            version: "1.0.0",
            os: "windows",
            arch: "x86_64",
            thread: "main",
            message: "index out of bounds",
            location: Some("app/src/pages/list.rs:10:5".into()),
            anchor: 0x7ff6_1234_5000,
            backtrace: "   0: 0x7ff612345678\n",
        })
    }

    #[test]
    fn report_records_what_a_bug_report_needs() {
        let r = sample();
        assert!(r.starts_with("=== Seiton 1.0.0 crashed at 2026-11-08T14:00:00+01:00\n"));
        assert_eq!(first_line(&r), "panic: index out of bounds");
        for line in [
            "at: app/src/pages/list.rs:10:5",
            "thread: main",
            "os: windows x86_64",
            "anchor: crash::install = 0x7ff612345000",
            "backtrace:\n   0: 0x7ff612345678",
        ] {
            assert!(r.contains(line), "{line:?} in\n{r}");
        }
    }

    #[test]
    fn reports_append_and_the_log_starts_over_when_too_big() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        assert_eq!(unseen(dir.path(), 0), None, "no log yet");
        append(&file, &sample());
        append(&file, &sample());
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.matches("=== Seiton").count(), 2);

        let modified = unseen(dir.path(), 0).expect("a fresh log is unseen");
        assert_eq!(unseen(dir.path(), modified), None, "already seen");

        std::fs::write(&file, vec![b'x'; MAX_BYTES as usize + 1]).unwrap();
        append(&file, &sample());
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("=== Seiton"), "started over");
    }

    /// The hook writes a report for a real panic on another thread and still lets the panic
    /// continue (the default hook runs, the thread ends with the panic).
    #[test]
    fn hook_writes_a_report_for_a_real_panic() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        let hook_file = file.clone();
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| append(&hook_file, &report_for(info))));
        let joined = std::thread::Builder::new()
            .name("crash-test".into())
            .spawn(|| panic!("boom {}", 42))
            .unwrap()
            .join();
        std::panic::set_hook(previous);
        assert!(joined.is_err());
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("panic: boom 42"), "{text}");
        assert!(text.contains("thread: crash-test"), "{text}");
        // `file!()` rather than a literal: on Windows the location is `app\src\crash.rs`.
        assert!(text.contains(&format!("at: {}:", file!())), "{text}");
    }
}
