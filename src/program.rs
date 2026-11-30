//! Starting the other programs Transclip uses: yt-dlp, ffmpeg and curl, and
//! a few of the system's own for `--report`.

use std::process::Command;

/// A command for the program `name`, as found on PATH, to run in
/// `working_folder`. Once the run is being stopped, this waits for that to
/// end it instead: nothing new is started.
///
/// On Windows, `Command::new` with a bare name looks in the folder
/// transclip.exe is in before PATH, where a look-alike yt-dlp.exe downloaded
/// alongside could be waiting, so the program is looked up on PATH here, and
/// Windows' own tools are taken from System32. Not found there, it's a
/// NotFound error, the same as a missing program anywhere else.
pub fn command(name: &str) -> std::io::Result<Command> {
    crate::cleanup::wait_if_stopping();
    crate::cleanup::starting_one();
    #[cfg(windows)]
    let mut command = windows::find(name).map(Command::new).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{name} isn't on PATH"),
        )
    })?;
    #[cfg(not(windows))]
    let mut command = Command::new(name);
    command.current_dir(working_folder());
    Ok(command)
}

/// Where the programs Transclip starts run. Not the folder Transclip was
/// started in, which could be anyone's (an unpacked download, a cloned
/// project): yt-dlp obeys a yt-dlp.conf it finds in the folder it runs in.
/// Every path they're given is a full one, so it makes no other difference.
///
/// The top folder, which only the system can write to; on Windows, the
/// Windows folder, the same (not a temporary folder, which TEMP can point at
/// one others share).
fn working_folder() -> std::path::PathBuf {
    #[cfg(windows)]
    return std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .filter(|dir| dir.is_absolute() && dir.is_dir())
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    #[cfg(not(windows))]
    std::path::PathBuf::from("/")
}

/// Whether `command(name)` would find the program, without starting it.
pub fn on_path(name: &str) -> bool {
    #[cfg(windows)]
    return windows::find(name).is_some();
    #[cfg(not(windows))]
    on_path_in(name, std::env::var_os("PATH"))
}

/// `on_path`, with `path` as the PATH.
#[cfg(not(windows))]
fn on_path_in(name: &str, path: Option<std::ffi::OsString>) -> bool {
    use std::os::unix::fs::PermissionsExt;
    // With no PATH, where the system looks then.
    let dirs = path.unwrap_or_else(|| "/usr/bin:/bin".into());
    // A relative entry would be looked in from the working folder.
    std::env::split_paths(&dirs).any(|dir| {
        std::fs::metadata(working_folder().join(dir).join(name))
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// Where the program `name` is that `command` runs, on Windows.
#[cfg(windows)]
pub fn locate(name: &str) -> Option<std::path::PathBuf> {
    windows::find(name)
}

/// `program` with `args`, as a command to type on Windows: the same one in
/// Command Prompt and PowerShell. A plain path is typed as it is. One with
/// spaces or other special characters has to be quoted, and then only Command
/// Prompt runs it as it is, and only PowerShell with `&` in front, so it's
/// given to PowerShell, which both can start. (A `$`, `%` or backtick, which
/// the two read differently, is beyond this.)
pub fn as_typed(program: &str, args: &str) -> String {
    if program
        .chars()
        .all(|c| c.is_alphanumeric() || r"\/:._-~".contains(c))
    {
        return format!("{program} {args}");
    }
    let program = program.replace('\'', "''");
    let args = args.replace('"', "'");
    format!("powershell -Command \"& '{program}' {args}\"")
}

#[cfg(windows)]
mod windows {
    use std::path::PathBuf;

    /// Where `command(name)` finds the program: Windows' own tools in
    /// System32, anything else in an absolute PATH entry.
    pub fn find(name: &str) -> Option<PathBuf> {
        let file = format!("{name}.exe");
        if matches!(name, "cmd" | "reg" | "curl" | "tar" | "powershell")
            && let Some(root) = std::env::var_os("SystemRoot")
        {
            let system = PathBuf::from(root).join("System32").join(&file);
            if system.is_file() {
                return Some(system);
            }
        }
        std::env::split_paths(&std::env::var_os("PATH")?)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(&file))
            .find(|p| p.is_file())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Audit B3: not wherever Transclip happens to be started.
    #[test]
    fn programs_run_in_a_folder_nobody_else_can_write_to() {
        let command = command(if cfg!(windows) { "cmd" } else { "sh" }).unwrap();
        let folder = command.get_current_dir().unwrap();
        assert_ne!(folder, std::env::current_dir().unwrap());
        #[cfg(not(windows))]
        assert_eq!(folder, std::path::Path::new("/"));
        #[cfg(windows)]
        assert!(folder.join("System32").is_dir(), "{}", folder.display());
    }

    /// With no PATH at all, a program is looked for where the system then
    /// looks (CodeRabbit, on #32).
    #[cfg(not(windows))]
    #[test]
    fn with_no_path_a_program_is_looked_for_where_the_system_looks() {
        assert!(on_path_in("sh", None));
        assert!(!on_path_in("no-such-program-as-this", None));
    }

    #[test]
    fn knows_whether_a_program_is_there_without_starting_it() {
        assert!(on_path(if cfg!(windows) { "cmd" } else { "sh" }));
        assert!(!on_path("no-such-program-as-this"));
    }

    /// Each tried in Command Prompt and PowerShell on Windows 10.
    #[test]
    fn programs_are_typed_so_both_windows_shells_run_them() {
        assert_eq!(
            as_typed(r"C:\Users\me\Python313\python.exe", "-V"),
            r"C:\Users\me\Python313\python.exe -V"
        );
        assert_eq!(
            as_typed(r"C:\Users\Jane Doe\tools\yt-dlp.exe", "-U"),
            r#"powershell -Command "& 'C:\Users\Jane Doe\tools\yt-dlp.exe' -U""#
        );
        assert_eq!(
            as_typed(r"C:\Users\Jo (R&D) O'Hara\python.exe", r#"-m pip "a[b]""#),
            r#"powershell -Command "& 'C:\Users\Jo (R&D) O''Hara\python.exe' -m pip 'a[b]'""#
        );
    }
}
