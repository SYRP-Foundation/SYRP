//! WP-1.1-04 B6: temporary files.
use syrp_io::{File, IoError, SpecialLocation, TemporaryFile, TemporaryFileOptions};

struct Temp(File);
impl Temp {
    fn new(name: &str) -> Result<Self, IoError> {
        let dir = File::special_location(SpecialLocation::TempDirectory)?
            .child_file(format!("syrp-b6-{name}-{}", std::process::id()));
        dir.create_directory()?;
        Ok(Self(dir))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = self.0.delete_recursively(false);
    }
}

#[test]
fn b6_names_and_deletion_on_drop() -> Result<(), IoError> {
    let dir = Temp::new("names")?;
    let target = dir.0.child_file("song.xml");
    let options = TemporaryFileOptions::default();
    let a = TemporaryFile::for_target(&target, options)?;
    let b = TemporaryFile::for_target(&target, options)?;
    assert_ne!(a.file(), b.file());
    assert_eq!(a.file().parent_directory(), dir.0);
    assert_eq!(a.file().file_extension(), ".xml");
    assert_eq!(a.target_file(), Some(&target));
    assert!(!a.file().exists()?);

    let hidden = TemporaryFileOptions {
        hidden: true,
        ..options
    };
    let h = TemporaryFile::for_target(&target, hidden)?;
    assert!(h.file().file_name().to_string_lossy().starts_with(".song"));

    let free = TemporaryFile::new(".tmp", options)?;
    let temp = File::special_location(SpecialLocation::TempDirectory)?;
    assert_eq!(free.file().parent_directory(), temp);
    assert_eq!(free.target_file(), None);
    let path = free.file().clone();
    path.create()?;
    assert!(free.overwrite_target_file_with_temporary().is_err());
    drop(free);
    assert!(!path.exists()?);
    Ok(())
}

#[test]
fn b6_overwrite_replaces_the_target() -> Result<(), IoError> {
    let dir = Temp::new("replace")?;
    let target = dir.0.child_file("data");
    for text in ["first", "second"] {
        let temporary = TemporaryFile::for_target(&target, TemporaryFileOptions::default())?;
        temporary.file().replace_with_text(text)?;
        temporary.overwrite_target_file_with_temporary()?;
        assert_eq!(target.load_file_as_string()?, text);
    }
    let unwritten = TemporaryFile::for_target(&target, TemporaryFileOptions::default())?;
    let error = unwritten
        .overwrite_target_file_with_temporary()
        .unwrap_err();
    assert!(error.to_string().contains("data_temp"), "{error}");
    assert_eq!(target.load_file_as_string()?, "second");
    assert_eq!(std::fs::read_dir(&dir.0)?.count(), 1);
    Ok(())
}

/// Needs a second writable volume; does nothing where `/dev/shm` is not one.
#[cfg(target_os = "linux")]
#[test]
fn b6_overwrite_across_volumes() -> Result<(), IoError> {
    use std::os::unix::fs::MetadataExt;
    let dir = Temp::new("volumes")?;
    let other = File::new("/dev/shm")?;
    let device = |f: &File| std::fs::metadata(f).map(|m| m.dev()).ok();
    if device(&other).is_none() || device(&other) == device(&dir.0) || !other.has_write_access()? {
        return Ok(());
    }
    let target = dir.0.child_file("data");
    target.replace_with_text("old")?;
    let away = other.child_file(format!("syrp-b6-{}", std::process::id()));
    away.replace_with_text("new")?;
    TemporaryFile::with_files(target.clone(), away.clone())
        .overwrite_target_file_with_temporary()?;
    assert_eq!(target.load_file_as_string()?, "new");
    assert!(!away.exists()?);
    assert_eq!(std::fs::read_dir(&dir.0)?.count(), 1);
    Ok(())
}

/// Another handle that forbids deletion blocks the rename until it closes.
#[cfg(windows)]
#[test]
fn b6_overwrite_waits_for_a_sharing_violation() -> Result<(), IoError> {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = Temp::new("sharing")?;
    let target = dir.0.child_file("data");
    target.replace_with_text("old")?;
    let open = || {
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&target)
    };
    let temporary = TemporaryFile::for_target(&target, TemporaryFileOptions::default())?;
    temporary.file().replace_with_text("new")?;

    let held = open()?;
    assert!(temporary.overwrite_target_file_with_temporary().is_err());
    assert_eq!(target.load_file_as_string()?, "old");

    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        drop(held);
    });
    temporary.overwrite_target_file_with_temporary()?;
    release.join().unwrap();
    assert_eq!(target.load_file_as_string()?, "new");
    Ok(())
}
