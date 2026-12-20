//! File operations of the Library page (LIBR-08): listing folders, renaming, moving to the
//! recycle bin. Executables are refused (Taiga's library page does the same).

use std::path::{Path, PathBuf};

/// Extensions treated as programs or scripts.
pub const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "exe", "bat", "cmd", "com", "msi", "msp", "ps1", "psm1", "lnk", "scr", "vbs", "vbe", "js",
    "jse", "wsf", "wsh", "hta", "jar", "sh", "app", "dll", "sys", "reg", "cpl", "msc", "pif",
    "appimage", "run", "bin",
];

/// Whether `path` names a program or script by its extension.
pub fn is_executable(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| EXECUTABLE_EXTENSIONS.contains(&e.as_str()))
}

/// Check a new file name (no folders, nothing Windows rejects).
pub fn validate_file_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name == "." || name == ".." {
        return Err("Enter a file name.".into());
    }
    if let Some(c) = name.chars().find(|c| {
        matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
    }) {
        if c.is_control() {
            return Err("File names cannot contain control characters.".into());
        }
        return Err(format!("File names cannot contain \"{c}\"."));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err("A file name cannot end with a dot or a space.".into());
    }
    Ok(())
}

/// Rename `path` to `new_name` in the same folder; returns the new path.
pub fn rename_file(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    if is_executable(path) {
        return Err("Executable files cannot be renamed.".into());
    }
    validate_file_name(new_name)?;
    let target = path.with_file_name(new_name);
    if is_executable(&target) {
        return Err("Cannot rename to an executable file.".into());
    }
    if target == path {
        return Ok(target);
    }
    let same_ignoring_case =
        target.to_string_lossy().to_lowercase() == path.to_string_lossy().to_lowercase();
    if target.exists() && !same_ignoring_case {
        return Err(format!("{new_name} already exists."));
    }
    std::fs::rename(path, &target).map_err(|e| format_io_error("rename file", &e))?;
    Ok(target)
}

/// Move a file or folder to the trash / recycle bin (never deletes permanently).
pub fn trash_path(path: &Path) -> Result<(), String> {
    if path.is_file() && is_executable(path) {
        return Err("Executable files cannot be deleted.".into());
    }
    if path.is_dir() && contains_executable(path) {
        return Err("Folder contains executable files; delete it in your file manager.".into());
    }
    trash::delete(path).map_err(|e| format_trash_error(&e))
}

fn format_io_error(action: &str, e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => format!("Could not {action}: file not found."),
        std::io::ErrorKind::PermissionDenied => format!("Could not {action}: permission denied."),
        std::io::ErrorKind::AlreadyExists => format!("Could not {action}: file already exists."),
        _ => format!("Could not {action}: {e}"),
    }
}

fn format_trash_error(e: &trash::Error) -> String {
    let bin = if cfg!(windows) {
        "the Recycle Bin"
    } else {
        "Trash"
    };
    match e {
        trash::Error::CouldNotAccess { .. } => {
            format!("Could not move to {bin}: permission denied.")
        }
        // `trash` only has this variant on Linux and the BSDs (its freedesktop backend).
        #[cfg(all(
            unix,
            not(target_os = "macos"),
            not(target_os = "ios"),
            not(target_os = "android")
        ))]
        trash::Error::FileSystem { source, .. } => {
            format_io_error(&format!("move to {bin}"), source)
        }
        _ => format!("Could not move to {bin}: {e}"),
    }
}

fn contains_executable(dir: &Path) -> bool {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .any(|e| e.file_type().is_file() && is_executable(e.path()))
}

/// One entry of a folder listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntryInfo {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
}

/// Folder contents for the file tree: folders first, then files, by name (case-insensitive);
/// hidden entries skipped. An unreadable folder lists nothing.
pub fn list_dir(dir: &Path) -> Vec<DirEntryInfo> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<DirEntryInfo> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let meta = std::fs::metadata(e.path()).ok()?;
            Some(DirEntryInfo {
                path: e.path(),
                name,
                is_dir: meta.is_dir(),
                size: if meta.is_dir() { 0 } else { meta.len() },
            })
        })
        .collect();
    out.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executables_and_names() {
        assert!(is_executable(Path::new("C:/x/setup.EXE")));
        assert!(is_executable(Path::new("run.ps1")));
        assert!(!is_executable(Path::new("Show - 01.mkv")));
        assert!(!is_executable(Path::new("noext")));
        assert!(validate_file_name("Show - 01.mkv").is_ok());
        assert!(validate_file_name("a/b.mkv").is_err());
        assert!(validate_file_name("a?.mkv").is_err());
        assert!(validate_file_name("  ").is_err());
        assert!(validate_file_name("a.mkv.").is_err());
    }

    #[test]
    fn rename_and_list() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.mkv");
        std::fs::write(&a, b"x").unwrap();
        std::fs::write(dir.path().join("b.mkv"), b"y").unwrap();
        std::fs::write(dir.path().join("tool.exe"), b"z").unwrap();
        std::fs::create_dir(dir.path().join("Sub")).unwrap();
        assert!(rename_file(&a, "b.mkv").unwrap_err().contains("exists"));
        assert!(rename_file(&a, "evil.exe").is_err());
        assert!(rename_file(&dir.path().join("tool.exe"), "tool2.exe").is_err());
        let c = rename_file(&a, "c.mkv").unwrap();
        assert!(c.exists() && !a.exists());
        let names: Vec<String> = list_dir(dir.path()).into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["Sub", "b.mkv", "c.mkv", "tool.exe"]);
        assert!(trash_path(&dir.path().join("tool.exe")).is_err());
        assert!(trash_path(dir.path()).is_err());
    }
}
