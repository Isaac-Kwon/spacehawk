use std::fs;
use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

/// Both steps, as a scan takes them.
fn check(access: &Access, path: &str) -> Result<PathBuf, String> {
    let folder = access.judge(path)?;
    access.confirm(&folder).map(|()| folder)
}

/// A folder that is deleted at the end of the test.
struct TempFolder(PathBuf);

impl TempFolder {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("hawk-mcp-access-{}-{count}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).expect("create a temporary folder");
        Self(path)
    }

    fn folder(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(&path).expect("create a folder");
        path
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn link(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).expect("create a link");
}

#[cfg(windows)]
fn link(target: &Path, link: &Path) {
    hawk_platform::launch::make_junction(link, target).expect("create a junction");
}

fn windows(text: &str) -> Result<String, String> {
    let plain = Plain::parse(text, Rules::Windows)?;
    let path = plain.to_path(Rules::Windows);
    Ok(path.to_str().expect("Unicode").to_string())
}

fn text(path: &Path) -> &str {
    path.to_str().expect("Unicode")
}

#[test]
fn windows_paths_get_one_plain_form() {
    for (given, plain) in [
        ("C:", r"C:\"),
        ("c:", r"C:\"),
        (r"c:\", r"C:\"),
        ("C:/", r"C:\"),
        (r"C:\Users\me", r"C:\Users\me"),
        ("c:/Users//me/", r"C:\Users\me"),
        (r"C:\a\.\b\..\c", r"C:\a\c"),
        (r"C:\..\..\a", r"C:\a"),
        (r"C:\\server\share", r"C:\server\share"),
        (r"D:\한글 폴더\.git", r"D:\한글 폴더\.git"),
        // Accepting short names would need the disk.
        (r"C:\PROGRA~1", r"C:\PROGRA~1"),
        (r"C:\console\com10\nullable", r"C:\console\com10\nullable"),
    ] {
        assert_eq!(windows(given).as_deref(), Ok(plain), "{given}");
    }
}

#[test]
fn network_and_device_paths_are_refused() {
    for path in [
        r"\\server\share",
        "//server/share",
        r"\/server\share",
        r"/\server/share",
        r"\\?\C:\Users",
        r"\\?\UNC\server\share",
        "//?/C:/Users",
        r"\\.\C:",
        r"\\.\pipe\x",
        r"\\",
    ] {
        for rules in [Rules::Windows, Rules::Unix] {
            let error = Plain::parse(path, rules).expect_err(path);
            assert!(error.contains("local folder"), "{path}: {error}");
        }
    }
}

#[test]
fn paths_that_are_not_absolute_are_refused() {
    for path in [
        "",
        "a",
        ".",
        "..",
        r"a\b",
        "C:a",
        r"C:a\b",
        "C:..",
        r"\Users",
        "/Users",
        r"\??\C:\Users",
        r"1:\",
        "é:\\",
        r"CC:\",
        " C:\\",
        "\"C:\\Users\"",
        "\0",
        "C:\\a\0b",
        "file:///C:/Users",
    ] {
        assert!(windows(path).is_err(), "{path:?}");
    }
    for path in ["", "a", "./a", "../a", "~", "C:", r"C:\Users", "/a\0b"] {
        assert!(Plain::parse(path, Rules::Unix).is_err(), "{path:?}");
    }
    assert!(windows(&format!(r"C:\{}", "a".repeat(MAX_PATH_CHARS))).is_err());
}

#[test]
fn names_with_a_special_meaning_are_refused() {
    for name in [
        "a:b",
        "a::$DATA",
        "a:b:$INDEX_ALLOCATION",
        "C:",
        "nul",
        "NUL.txt",
        "Con",
        "aux.a.b",
        "PRN",
        "com1",
        "COM0",
        "lpt9.x",
        "COM¹",
        "NUL .txt",
        "conin$",
        "CONOUT$",
        "a.",
        "a ",
        "...",
        ".. ",
        "a*",
        "a?",
        "a|b",
        "a\"",
        "a\nb",
    ] {
        assert!(windows(&format!(r"C:\x\{name}")).is_err(), "{name:?}");
        assert!(windows(&format!(r"C:\{name}\x")).is_err(), "{name:?}");
        // Leaving such a folder again does not make it acceptable.
        assert!(windows(&format!(r"C:\{name}\..\x")).is_err(), "{name:?}");
    }
}

#[test]
fn unix_paths_are_resolved_as_text() {
    for (given, plain) in [
        ("/", "/"),
        ("/a//b/", "/a/b"),
        ("/a/./../b", "/b"),
        ("/..", "/"),
    ] {
        let path = Plain::parse(given, Rules::Unix).map(|plain| plain.to_path(Rules::Unix));
        assert_eq!(path, Ok(PathBuf::from(plain)), "{given}");
    }
}

#[test]
fn folders_are_compared_by_component() {
    let within = |path: &str, folder: &str, rules: Rules| {
        let path = Plain::parse(path, rules).expect("valid");
        path.is_within(&Plain::parse(folder, rules).expect("valid"), rules)
    };
    for (path, folder, expected) in [
        (r"C:\Users\me", r"C:\Users\me", true),
        (r"c:\users\ME\a", r"C:\Users\me", true),
        (r"C:\ÄÖ\한글", r"c:\ÄÖ", true),
        // Only ASCII letters are compared without case.
        (r"C:\ÄÖ\한글", r"C:\äö", false),
        (r"C:\Users\me", r"C:\", true),
        (r"C:\Users\meg", r"C:\Users\me", false),
        (r"C:\Users", r"C:\Users\me", false),
        (r"D:\Users\me", r"C:\Users\me", false),
        (r"C:\Users\me\..\you", r"C:\Users\me", false),
        // Different folders, although simple ways of ignoring case take them for the same.
        (r"C:\strasse", r"C:\straße", false),
        (r"C:\fıle", r"C:\file", false),
        // Windows keeps the micro sign and the Greek letter apart; Unicode does not.
        ("C:\\\u{B5}x", "C:\\\u{3BC}x", false),
        (r"c:\USERS\ME", r"C:\Users\me", true),
        (r"C:\PROGRA~1\a", r"C:\Program Files", false),
    ] {
        assert_eq!(within(path, folder, Rules::Windows), expected, "{path}");
    }
    assert!(within("/a/b", "/a", Rules::Unix));
    assert!(!within("/A/b", "/a", Rules::Unix));
    assert!(!within("/ab", "/a", Rules::Unix));
}

#[test]
fn an_existing_folder_is_accepted_and_others_are_not() {
    let temp = TempFolder::new();
    let folder = temp.folder("a");
    fs::write(temp.0.join("file"), "x").expect("write");
    let access = Access::new(&[]).expect("no limit");
    assert!(access.allowed().is_empty());
    assert_eq!(check(&access, text(&folder)), Ok(folder.clone()));
    let detour = temp.0.join("missing").join("..").join("a");
    assert_eq!(check(&access, text(&detour)), Ok(folder));

    let error = check(&access, text(&temp.0.join("missing"))).expect_err("missing");
    assert!(error.contains("there is no folder"), "{error}");
    let error = check(&access, text(&temp.0.join("file"))).expect_err("a file");
    assert!(error.contains("not a folder"), "{error}");
    assert!(check(&access, text(&temp.0.join("file").join("x"))).is_err());
}

#[test]
fn nothing_is_reached_through_a_link() {
    let temp = TempFolder::new();
    let real = temp.folder("real");
    temp.folder("real/inside");
    let allowed = temp.folder("allowed");
    let way_out = allowed.join("link");
    link(&real, &way_out);

    for access in [
        Access::new(&[]),
        Access::new(std::slice::from_ref(&allowed)),
    ] {
        let access = access.expect("valid");
        for path in [
            way_out.clone(),
            way_out.join("inside"),
            // The link is reported and not what is missing behind it.
            way_out.join("missing"),
        ] {
            let error = check(&access, text(&path)).expect_err("a link");
            assert!(error.contains("link is a link or junction"), "{error}");
        }
    }
    let error = Access::new(&[way_out.join("inside")]).expect_err("a link");
    assert!(error.starts_with("cannot allow"), "{error}");
}

#[test]
fn only_allowed_folders_are_scanned() {
    let temp = TempFolder::new();
    let me = temp.folder("me");
    let inside = temp.folder("me/inside");
    let meg = temp.folder("meg");
    let access = Access::new(std::slice::from_ref(&me)).expect("valid");
    assert_eq!(access.allowed(), std::slice::from_ref(&me));

    assert_eq!(check(&access, text(&me)), Ok(me.clone()));
    assert_eq!(check(&access, text(&inside)), Ok(inside.clone()));
    for outside in [
        &meg,
        &temp.0,
        &me.join("..").join("meg"),
        &temp.0.join("missing"),
    ] {
        let error = check(&access, text(outside)).expect_err("outside");
        assert!(error.contains("outside the folders"), "{error}");
        assert!(error.ends_with(text(&me)), "{error}");
    }

    assert!(access.permits(&me));
    assert!(access.permits(&inside));
    assert!(!access.permits(&meg));
    assert!(!access.permits(&temp.0));
    assert!(!access.permits(Path::new("relative")));
    assert!(Access::default().permits(&temp.0));
    assert!(!Access::default().permits(Path::new(r"\\server\share")));
}

#[test]
fn allowed_folders_follow_the_same_rules() {
    let temp = TempFolder::new();
    for folder in [
        PathBuf::new(),
        PathBuf::from("relative"),
        PathBuf::from("//server/share"),
        temp.0.join("missing"),
    ] {
        let error = Access::new(std::slice::from_ref(&folder)).expect_err("invalid");
        assert!(error.starts_with("cannot allow"), "{error}");
    }
}

#[test]
fn the_same_folder_is_recognized() {
    let temp = TempFolder::new();
    assert!(same_folder(&temp.0, &temp.0));
    assert!(!same_folder(&temp.0, &temp.0.join("a")));
    let upper = PathBuf::from(text(&temp.0).to_uppercase());
    assert_eq!(same_folder(&temp.0, &upper), cfg!(windows));
}

#[test]
fn network_drives_are_recognized_by_their_real_path() {
    for (real, expected) in [
        (r"\\?\UNC\server\share\", true),
        (r"\\?\unc\server\share", true),
        (r"\\server\share", true),
        (r"\\?\C:\", false),
        (r"\\?\Volume{1}\", false),
        ("/", false),
    ] {
        assert_eq!(is_network(Path::new(real)), expected, "{real}");
    }
}
