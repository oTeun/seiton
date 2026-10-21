//! Episode thumbnails from the user's own files (#147): mpv saves one frame as a JPEG, for
//! episode cards without an AniZip still. Opt-in; no new dependency, mpv is already required.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A frame that takes longer than this (network share, broken file) is given up.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// Width of the saved frame; the height keeps the aspect.
pub const WIDTH: u32 = 640;
/// Where in the file the frame is taken: past the opening, before anything big happens.
const AT: &str = "22%";
/// The file mpv's image output writes first.
const FIRST_FRAME: &str = "00000001.jpg";

/// Command line that saves one frame of `file` into `out_dir`. `--no-config` keeps the user's
/// shaders, scripts and resume settings out of it.
pub fn command_line(
    executable: Option<&Path>,
    file: &Path,
    out_dir: &Path,
) -> (PathBuf, Vec<String>) {
    let exe = executable.map_or_else(|| PathBuf::from("mpv"), Path::to_path_buf);
    let args = vec![
        "--no-config".into(),
        "--really-quiet".into(),
        "--no-audio".into(),
        "--sid=no".into(),
        "--hr-seek=no".into(),
        format!("--start={AT}"),
        "--frames=1".into(),
        format!("--vf=scale={WIDTH}:-2"),
        "--vo=image".into(),
        "--vo-image-format=jpg".into(),
        "--vo-image-jpeg-quality=85".into(),
        format!("--vo-image-outdir={}", out_dir.to_string_lossy()),
        "--".into(),
        file.to_string_lossy().into_owned(),
    ];
    (exe, args)
}

/// Save a frame of `file` into the empty directory `out_dir` and return its path. Blocks for up
/// to [`TIMEOUT`]; run it on a worker thread.
pub fn make(executable: Option<&Path>, file: &Path, out_dir: &Path) -> io::Result<PathBuf> {
    let (exe, args) = command_line(executable, file, out_dir);
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS: no console window flashing up per thumbnail.
        cmd.creation_flags(0x0000_0008);
    }
    let mut child = cmd.spawn()?;
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "mpv took too long"));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let out = out_dir.join(FIRST_FRAME);
    if status.success() && out.is_file() {
        Ok(out)
    } else {
        Err(io::Error::other(format!("mpv saved no frame ({status})")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_scaled_frame_without_the_user_config() {
        let (exe, args) = command_line(None, Path::new("ep 01.mkv"), Path::new("out"));
        assert_eq!(exe, PathBuf::from("mpv"));
        assert_eq!(args[0], "--no-config");
        assert!(args.contains(&"--frames=1".to_string()));
        assert!(args.contains(&"--start=22%".to_string()));
        assert!(args.contains(&"--vf=scale=640:-2".to_string()));
        assert!(args.contains(&"--vo-image-outdir=out".to_string()));
        // The file comes after `--`, so a name starting with "-" is not an option.
        assert_eq!(&args[args.len() - 2..], ["--", "ep 01.mkv"]);
        let (exe, _) = command_line(
            Some(Path::new("C:/mpv/mpv.exe")),
            Path::new("a"),
            Path::new("o"),
        );
        assert_eq!(exe, PathBuf::from("C:/mpv/mpv.exe"));
    }

    #[test]
    fn a_missing_mpv_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let r = make(
            Some(Path::new("/nonexistent/mpv")),
            Path::new("a.mkv"),
            dir.path(),
        );
        assert!(r.is_err());
    }
}
