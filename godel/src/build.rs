//! This binary's build.

use std::os::unix::fs::MetadataExt;

use wire::Build;

/// The build of the running binary, from its file's size and time, so any
/// two binaries differ. `/proc/self/exe` still answers once an upgrade has
/// replaced the file.
pub fn own() -> std::io::Result<Build> {
    let exe = std::fs::metadata("/proc/self/exe")?;
    Ok(Build(format!(
        "{}-{}.{}",
        exe.size(),
        exe.mtime(),
        exe.mtime_nsec()
    )))
}
