use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn verification_rejects_directory_replacement_permissions_and_symlinks()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("workspace");
    let nested = root.join("nested");
    let detached = temp.path().join("detached");
    fs::create_dir_all(&nested)?;
    let dir = Dir::open_ambient_dir(&root, cap_std::ambient_authority())?;
    let name = OsStr::new("nested");
    let original = io::open_dir_nofollow(&dir, name)?;
    let mut tree = Directory {
        stamp: Stamp::from(&dir.dir_metadata()?),
        entries: vec![(
            name.to_owned(),
            Entry::Directory(Directory {
                stamp: Stamp::from(&original.dir_metadata()?),
                entries: Vec::new(),
            }),
        )],
    };
    assert!(verify_directory(&dir, &tree, Instant::now()));
    let permissions = fs::metadata(&nested)?.permissions();
    fs::set_permissions(
        &nested,
        fs::Permissions::from_mode(permissions.mode() ^ 0o100),
    )?;
    assert!(!verify_directory(&dir, &tree, Instant::now()));
    fs::set_permissions(&nested, permissions)?;
    fs::rename(&nested, &detached)?;
    fs::create_dir(&nested)?;
    // Isolate the child checks from the root's own mutation checks.
    tree.stamp = Stamp::from(&dir.dir_metadata()?);
    assert!(!verify_directory(&dir, &tree, Instant::now()));
    fs::remove_dir(&nested)?;
    symlink(&detached, &nested)?;
    tree.stamp = Stamp::from(&dir.dir_metadata()?);
    assert!(!verify_directory(&dir, &tree, Instant::now()));
    Ok(())
}
