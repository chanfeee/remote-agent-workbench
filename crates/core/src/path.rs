//! Remote Linux paths are POSIX paths even when the client runs on Windows.
use std::borrow::Cow;

pub fn absolute(path: &str) -> bool {
    path.starts_with('/') && !path.chars().any(char::is_control)
}

fn has_dot_components(path: &str) -> bool {
    path.split('/').any(|part| matches!(part, "." | ".."))
}

/// Reverse a native Windows rewrite of a remote POSIX path without resolving components.
pub fn windows_rewritten_posix(path: &str) -> Option<String> {
    if path.chars().any(char::is_control) {
        return None;
    }
    let verbatim = path.strip_prefix(r"\\?\");
    let path = verbatim.unwrap_or(path);
    let rooted = match path.as_bytes() {
        [drive, b':', ..] if drive.is_ascii_alphabetic() => &path[2..],
        _ if verbatim.is_none() => path,
        _ => return None, // A verbatim path must be drive-rooted, excluding UNC and devices.
    };
    let mut posix = rooted.replace('\\', "/");
    if !posix.starts_with('/') || posix.contains("//") || has_dot_components(&posix) {
        return None;
    }
    if posix.len() > 1 && posix.ends_with('/') {
        posix.pop();
    }
    Some(posix)
}

/// Interpret paths from a native Codex host for use in the remote POSIX workspace.
pub fn native_remote_posix(path: &str, windows: bool) -> Option<Cow<'_, str>> {
    if windows && !path.starts_with('/') {
        return windows_rewritten_posix(path).map(Cow::Owned);
    }
    // Already-POSIX paths can contain literal backslashes after the root.
    let unc = windows && (path.starts_with("//") || path.starts_with(r"/\"));
    (absolute(path) && !unc && !has_dot_components(path)).then_some(Cow::Borrowed(path))
}

pub fn matches_native_remote(actual: &str, expected_posix: &str, windows: bool) -> bool {
    actual == expected_posix
        || (windows && native_remote_posix(actual, windows).as_deref() == Some(expected_posix))
}

/// A remote executable's parent directory, when it can be a single PATH entry.
pub fn executable_directory(path: &str) -> Option<&str> {
    let (directory, _) = path.rsplit_once('/')?;
    if !absolute(path) || directory.contains(':') {
        return None;
    }
    Some(if directory.is_empty() { "/" } else { directory })
}

pub fn relative(path: &str) -> bool {
    !path.starts_with('/')
        && !path.contains('\0')
        && path
            .split('/')
            .all(|part| part.is_empty() || !matches!(part, "." | ".."))
}

pub fn within(path: &str, root: &str) -> bool {
    absolute(path)
        && absolute(root)
        && !path.split('/').any(|part| part == "..")
        && (path == root
            || root == "/"
            || path
                .strip_prefix(root.trim_end_matches('/'))
                .is_some_and(|tail| tail.starts_with('/')))
}

pub fn file_url(path: &str) -> Result<url::Url, url::ParseError> {
    if !absolute(path) || has_dot_components(path) {
        return Err(url::ParseError::RelativeUrlWithoutBase);
    }
    let mut segments = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .peekable();
    let mut url = if let Some([drive, b'|']) = segments.peek().map(|first| first.as_bytes())
        && drive.is_ascii_alphabetic()
    {
        // The file URL parser would otherwise reinterpret this POSIX segment as a drive.
        let drive = char::from(*drive);
        segments.next();
        url::Url::parse(&format!("file:///{drive}%7C"))?
    } else {
        url::Url::parse("file:///")?
    };
    url.path_segments_mut()
        .map_err(|()| url::ParseError::RelativeUrlWithoutBase)?
        .extend(segments);
    Ok(url)
}

#[cfg(test)]
mod tests {
    #[test]
    fn reverses_windows_path_rewrites_without_folding_case() {
        for (input, expected) in [
            (r"C:\remote\project", "/remote/project"),
            (r"\\?\C:\remote\project", "/remote/project"),
            (r"\remote\project", "/remote/project"),
            ("C:/remote/project", "/remote/project"),
            (r"d:\Remote\project\", "/Remote/project"),
            (r"C:\", "/"),
            (r"\\?\C:\", "/"),
            (r"\", "/"),
            ("C:/", "/"),
        ] {
            assert_eq!(
                super::windows_rewritten_posix(input).as_deref(),
                Some(expected)
            );
        }
        assert!(!super::matches_native_remote(
            r"C:\Remote\project",
            "/remote/project",
            true
        ));
        assert!(!super::matches_native_remote(
            r"C:\remote\project",
            "/remote/project",
            false
        ));
        assert!(super::matches_native_remote(
            r"/remote/a\b",
            r"/remote/a\b",
            true
        ));
        assert_eq!(
            super::native_remote_posix(r"/remote/a\b", true).as_deref(),
            Some(r"/remote/a\b")
        );
    }

    #[test]
    fn rejects_ambiguous_windows_path_rewrites() {
        for input in [
            "",
            "C:",
            "C:relative",
            r"relative\path",
            r"\\server\share",
            "//server/share",
            r"/\server\share",
            r"\\?\UNC\server\share",
            r"\\?\Volume{guid}\remote",
            r"\\.\C:\remote",
            r"C:\remote\\project",
            r"C:\remote\project\\",
            r"C:\remote\project\..\other",
            r"C:\remote\.\project",
            "C:\\remote\\project\n",
        ] {
            assert_eq!(super::windows_rewritten_posix(input), None, "{input:?}");
            assert_eq!(super::native_remote_posix(input, true), None, "{input:?}");
        }
    }

    #[test]
    fn remote_roots_do_not_depend_on_the_host_platform() -> Result<(), url::ParseError> {
        assert!(super::within("/workspace/a/file", "/workspace/a"));
        assert!(!super::within("/workspace/ab", "/workspace/a"));
        assert!(!super::within("/workspace/a/../b", "/workspace/a"));
        assert!(!super::absolute(r"C:\workspace"));
        for (path, url) in [
            ("/", "file:///"),
            ("/workspace/a b", "file:///workspace/a%20b"),
            (r"/remote/a\b", "file:///remote/a%5Cb"),
            ("/remote/a%20b", "file:///remote/a%2520b"),
            ("/remote/%2e%2e", "file:///remote/%252e%252e"),
            ("/c|/foo", "file:///c%7C/foo"),
        ] {
            assert_eq!(super::file_url(path)?.as_str(), url);
        }
        for path in ["/remote/./project", "/remote/../etc"] {
            assert!(super::file_url(path).is_err());
            assert_eq!(super::native_remote_posix(path, false), None);
            assert_eq!(super::native_remote_posix(path, true), None);
        }
        Ok(())
    }
}
