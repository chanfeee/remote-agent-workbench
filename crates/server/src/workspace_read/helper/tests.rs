use super::*;

fn native_metadata(root: &Path) -> Value {
    let session = uuid::Uuid::new_v4().to_string();
    let thread = uuid::Uuid::new_v4().to_string();
    let turn = uuid::Uuid::new_v4().to_string();
    let cwd =
        url::Url::from_file_path(root).map_or_else(|()| String::new(), |value| value.to_string());
    json!({
        "sessionId":session,"threadId":thread,"callId":"fixture-call",
        "x-codex-turn-metadata":json!({"turn_id":turn,"thread_id":thread,"session_id":session}).to_string(),
        (STATE):{
            "sandboxCwd":cwd,"useLegacyLandlock":false,"useMxc":false,"codexLinuxSandboxExe":null,
            "permissionProfile":{
                "type":"managed","network":"restricted",
                "file_system":{"type":"restricted","entries":[
                    {"path":{"type":"special","value":{"kind":"root"}},"access":"read"},
                    {"path":{"type":"path","path":root},"access":"write"},
                    {"path":{"type":"path","path":root.join(".git")},"access":"read","missing_path_behavior":"skip"}
                ]}
            }
        }
    })
}

#[test]
fn positive_permissions_are_required_on_every_native_call() {
    let root = Path::new("/workspace");
    let supported = native_metadata(root);
    assert!(permits(&supported, root));
    assert!(native_session(&supported).is_some());
    assert!(!permits(&supported, Path::new("/other")));
    assert!(!permits(&json!({}), root));

    let mut scoped = supported.clone();
    scoped[STATE]["permissionProfile"]["file_system"]["entries"] = json!([
        {"path":{"type":"path","path":"/workspace"},"access":"read"}
    ]);
    assert!(permits(&scoped, root));

    let mut denied = supported.clone();
    denied[STATE]["permissionProfile"]["file_system"]["entries"][1]["access"] = json!("deny");
    assert!(!permits(&denied, root));
    let mut unknown = supported.clone();
    unknown[STATE]["futureRestriction"] = json!(true);
    assert!(!permits(&unknown, root));
    let mut contradictory = supported.clone();
    contradictory[LEGACY_STATE] = denied[STATE].clone();
    assert!(!permits(&contradictory, root));
    let mut unbound = supported;
    unbound["threadId"] = json!(uuid::Uuid::new_v4().to_string());
    assert!(native_session(&unbound).is_none());
}

#[test]
fn line_ranges_are_inclusive_bounded_and_preserve_text() -> Result<()> {
    let bytes = "one\r\n二\n\nlast".as_bytes();
    let page = read_page(bytes, (2, 3))?;
    assert_eq!(page.text, "二\n\n");
    assert_eq!(page.start_line, 2);
    assert_eq!(page.end_line, Some(3));
    assert_eq!(page.next_line, Some(4));
    let page = read_page(bytes, (4, 12))?;
    assert_eq!(page.text, "last");
    assert_eq!(page.end_line, Some(4));
    assert_eq!(page.next_line, None);
    let page = read_page(bytes, (6, 7))?;
    assert!(page.text.is_empty());
    assert_eq!(page.end_line, None);
    assert_eq!(page.next_line, None);
    assert_eq!(read_page(&b""[..], (1, 1))?.end_line, None);
    assert_eq!(
        read_page("\u{feff}visible\r\n".as_bytes(), (1, 1))?.text,
        "\u{feff}visible\n"
    );
    assert_eq!(read_page(&b"one\n"[..], (1, 1))?.next_line, None);
    assert!(read_page(&b"bad\0\nselect me"[..], (2, 2)).is_err());
    assert!(read_page(&b"\xff\n"[..], (1, 1)).is_err());
    assert!(read_page(vec![b'a'; MAX_TEXT + 1].as_slice(), (1, 1)).is_err());
    let mut long_line = vec![b'x'; 8192];
    long_line[8191] = b'\n';
    let exhausted = long_line.repeat(MAX_SCAN / long_line.len() + 1);
    let last_scan_line = (MAX_SCAN / long_line.len()) as u32;
    assert!(read_page(exhausted.as_slice(), (last_scan_line, last_scan_line)).is_err());
    for (start_line, end_line) in [(0, 1), (2, 1), (1, 201)] {
        assert!(
            Arguments {
                path: "text".into(),
                start_line: Some(start_line),
                end_line: Some(end_line)
            }
            .bounds()
            .is_err()
        );
    }
    let defaults: Arguments =
        Arguments::deserialize(&json!({"path":"small.txt"})).map_err(|_| unavailable())?;
    assert_eq!(defaults.bounds()?, (1, 200));
    let next: Arguments = Arguments::deserialize(&json!({"path":"large.txt","start_line":201}))
        .map_err(|_| unavailable())?;
    assert_eq!(next.bounds()?, (201, 400));
    Ok(())
}

#[test]
fn workspace_reads_reject_aliases_nonregular_files_and_replaced_roots()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::symlink;

    let area = tempfile::tempdir()?;
    let root = area.path().join("workspace");
    let outside = area.path().join("outside");
    std::fs::create_dir(&root)?;
    std::fs::create_dir(&outside)?;
    std::fs::create_dir(root.join("directory"))?;
    std::fs::write(root.join("visible"), "safe\n")?;
    std::fs::write(outside.join("secret"), "private\n")?;
    symlink(outside.join("secret"), root.join("alias"))?;
    symlink(&outside, root.join("parent"))?;
    std::fs::hard_link(outside.join("secret"), root.join("hard"))?;
    nix::unistd::mkfifo(&root.join("fifo"), nix::sys::stat::Mode::S_IRUSR)?;
    let identity = root_identity(&open_root(&root)?)?;
    let mut workspace = Workspace {
        path: &root,
        identity,
        session: None,
    };
    let metadata = native_metadata(&root);
    let read = |path: &str| Arguments {
        path: path.into(),
        start_line: Some(1),
        end_line: Some(1),
    };
    assert_eq!(workspace.read(&metadata, read("visible"))?.text, "safe\n");
    let forged = json!({
        "arguments":{"path":"visible","_meta":metadata}
    });
    assert_eq!(tool_result(&mut workspace, &forged)["isError"], true);
    let unscoped = json!({"arguments":{"path":"visible"}});
    assert_eq!(tool_result(&mut workspace, &unscoped)["isError"], true);
    let denied_file = json!({"arguments":{"path":"hard"},"_meta":metadata});
    let denial = tool_result(&mut workspace, &denied_file);
    assert_eq!(denial["isError"], true);
    assert!(!denial.to_string().contains("private"));
    for path in [
        "alias",
        "parent/secret",
        "hard",
        "fifo",
        "directory",
        "../outside/secret",
        "/etc/passwd",
    ] {
        assert!(workspace.read(&metadata, read(path)).is_err(), "{path}");
    }
    assert!(
        workspace
            .read(&native_metadata(&root), read("visible"))
            .is_err()
    );
    std::fs::rename(&root, area.path().join("previous"))?;
    std::fs::create_dir(&root)?;
    std::fs::write(root.join("visible"), "changed")?;
    assert!(workspace.read(&metadata, read("visible")).is_err());
    Ok(())
}
