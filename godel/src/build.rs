//! This binary's build.

use std::os::unix::fs::MetadataExt;

use wire::Build;

/// The build of the running binary, from its file's size and time, so any
/// two binaries differ. On Linux, `/proc/self/exe` still answers once an
/// upgrade has replaced the file; on macOS the binary's path is read, so a
/// binary replaced before this runs reports the new file's build.
pub fn own() -> std::io::Result<Build> {
    of(&exe()?)
}

/// The build of the binary file at `path`, as its own [`own`] would say, so
/// a daemon's build tells whether a file is the one it runs.
pub fn of(path: &std::path::Path) -> std::io::Result<Build> {
    let file = std::fs::metadata(path)?;
    Ok(Build(format!(
        "{}-{}.{}",
        file.size(),
        file.mtime(),
        file.mtime_nsec()
    )))
}

#[cfg(target_os = "linux")]
fn exe() -> std::io::Result<std::path::PathBuf> {
    Ok("/proc/self/exe".into())
}

#[cfg(target_os = "macos")]
fn exe() -> std::io::Result<std::path::PathBuf> {
    std::env::current_exe()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn own_is_this_binarys_file() {
        let exe = std::fs::metadata(std::env::current_exe().unwrap()).unwrap();
        assert_eq!(
            own().unwrap(),
            Build(format!(
                "{}-{}.{}",
                exe.size(),
                exe.mtime(),
                exe.mtime_nsec()
            ))
        );
    }
}
