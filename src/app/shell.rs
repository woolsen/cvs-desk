//! Handing a working file to the program the system associates with it.
//!
//! "Edit" opens the file the way Explorer would, so the program the user picked for that
//! file type is the one that starts. A preferences field naming one program for every file
//! ignored both the type and that choice.

use std::path::Path;

/// Open `path` with the program the system associates with its type.
///
/// The error says what went wrong without naming the file: the caller writes it into the
/// diagnostics log, which keeps the user's folders out.
pub fn open(path: &Path) -> Result<(), String> {
    // A path that is already gone would make the shell show its own "cannot find" dialog;
    // report it here instead, so the window shows one status line like any other failure.
    if !path.exists() {
        return Err("the file is no longer on disk".into());
    }
    #[cfg(windows)]
    {
        windows::open(path)
    }
    #[cfg(not(windows))]
    {
        other::open(path)
    }
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    const SW_SHOWNORMAL: i32 = 1;
    /// ShellExecuteW returns a number above 32 when the program started; at or below it
    /// the value is one of the SE_ERR_* codes.
    const LAST_SUCCESS: isize = 32;

    // The same direct call the trash helper makes, so no extra crate is needed for one
    // shell function.
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }

    pub(super) fn open(path: &Path) -> Result<(), String> {
        // The caller passes an absolute path: the shell resolves a relative one against
        // the process folder, which is not the working copy's folder.
        let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let verb: Vec<u16> = "open".encode_utf16().chain([0]).collect();
        let code = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if code > LAST_SUCCESS {
            Ok(())
        } else {
            Err(format!("the shell refused to open it (error {})", code))
        }
    }
}

#[cfg(not(windows))]
mod other {
    use std::path::Path;

    pub(super) fn open(path: &Path) -> Result<(), String> {
        // The window is built for Windows; the other systems only have to keep it
        // compiling and open the file with the desktop's own handler.
        let program = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        std::process::Command::new(program)
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::open;

    #[test]
    fn a_file_that_is_gone_is_not_handed_to_the_shell() {
        let path = std::env::temp_dir().join("cvsdesk-no-such-working-file.txt");
        std::fs::remove_file(&path).ok();
        let error = match open(&path) {
            Ok(()) => panic!("a missing file cannot be opened"),
            Err(error) => error,
        };
        assert!(error.contains("no longer on disk"), "{}", error);
    }
}
