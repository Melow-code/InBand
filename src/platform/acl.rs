//! The access list of a private file on Windows: one entry, for the current user, with no entry
//! from the parent directory.
//!
//! The functions here only read and make text: the Windows module runs `whoami` and `icacls`. Thus
//! the tests run on each system.

use std::ffi::OsString;
use std::path::Path;

/// Returns the security id of the user in the output of `whoami /user /fo csv /nh`, for example
/// `"host\user","S-1-5-21-1-2-3-1001"`.
pub(crate) fn sid_from_whoami(output: &str) -> Option<String> {
    let line = output.lines().find(|line| !line.trim().is_empty())?;
    let last = line.trim().rsplit(',').next()?;
    let sid = last.trim().trim_matches('"');
    let valid = sid.starts_with("S-1-")
        && sid.len() <= 184
        && sid
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'-' || byte == b'S');
    valid.then(|| sid.to_owned())
}

/// Returns the arguments of `icacls` that give `path` one entry: full control for `sid`. The
/// entries of the parent directory go away. On a directory, the files and directories that are
/// made in it later get the same entry.
///
/// `icacls` keeps an explicit entry of another user. A file that the application makes has none.
pub(crate) fn icacls_args(path: &Path, sid: &str, directory: bool) -> Vec<OsString> {
    let rights = if directory { "(OI)(CI)F" } else { "F" };
    vec![
        path.as_os_str().to_owned(),
        "/inheritance:r".into(),
        "/grant:r".into(),
        format!("*{sid}:{rights}").into(),
        // A file that the user cannot change stops the command with an error.
        "/q".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_sid_of_whoami() {
        assert_eq!(
            sid_from_whoami("\"host\\user\",\"S-1-5-21-11-22-33-1001\"\r\n").as_deref(),
            Some("S-1-5-21-11-22-33-1001")
        );
        assert_eq!(
            sid_from_whoami("\n\"a,b\\c\",\"S-1-5-18\"").as_deref(),
            Some("S-1-5-18")
        );
        for bad in [
            "",
            "\"host\\user\"",
            "\"u\",\"S-1-5;x\"",
            "\"u\",\"1-5-18\"",
        ] {
            assert_eq!(sid_from_whoami(bad), None, "{bad}");
        }
    }

    #[test]
    fn gives_one_entry_to_the_user() {
        let file = icacls_args(Path::new("C:/data/tokens.env"), "S-1-5-21-1", false);
        assert_eq!(
            file,
            [
                "C:/data/tokens.env",
                "/inheritance:r",
                "/grant:r",
                "*S-1-5-21-1:F",
                "/q"
            ]
            .map(OsString::from)
        );
        let directory = icacls_args(Path::new("C:/data"), "S-1-5-21-1", true);
        assert_eq!(directory[3], OsString::from("*S-1-5-21-1:(OI)(CI)F"));
    }
}
