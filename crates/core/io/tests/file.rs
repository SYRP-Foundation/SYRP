//! WP-1.1-04 file behaviour, isolated per test.
use std::{fs, io::Write};
use syrp_io::{
    File, FileInputSource, FileInputStream, FileOutputStream, InputSource, InputStream, IoError,
    OutputStream,
};
use syrp_sys::Time;

struct Temp(File);
impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("syrp-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(File::new(dir).unwrap())
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn b1_paths() -> Result<(), IoError> {
    assert!(File::new("relative").is_err());
    let dir = File::from_cwd_relative(".")?;
    for (a, b, equal) in [
        ("a", "A", cfg!(any(windows, target_os = "macos"))),
        ("one/../a", "a", true),
        ("ab", "a", false),
    ] {
        let (x, y) = (dir.child_file(a), dir.child_file(b));
        assert_eq!(x == y, equal);
        assert_eq!(x.cmp(&y).is_eq(), equal);
    }
    let f = dir.child_file("a/./b/../c.tar.gz");
    assert_eq!(f.file_name(), "c.tar.gz");
    assert_eq!(f.file_extension(), ".gz");
    assert_eq!(f.file_name_without_extension(), "c.tar");
    assert_eq!(f.with_file_extension("wav"), f.sibling_file("c.tar.wav"));
    assert!(f.is_a_child_of(&dir));
    assert!(!dir.is_a_child_of(&dir));
    assert_eq!(dir.child_file(f.relative_path_from(&dir)), f);
    assert_eq!(File::create_legal_file_name("a:b<>?*"), "ab");
    Ok(())
}
#[test]
fn b2_files() -> Result<(), IoError> {
    let root = &Temp::new("files").0;
    let dir = root.child_file("a");
    let f = dir.child_file("data.txt");
    f.create()?;
    f.replace_with_text("one\r\n")?;
    f.create()?;
    f.append_text("two")?;
    assert_eq!(f.read_lines()?, ["one", "two"]);
    assert_eq!(f.size()?, 8);
    assert!(f.has_write_access()?);
    assert!(f.volume_total_size()? >= f.bytes_free_on_volume()?);
    let stamp = Time::from_millis(1_700_000_000_000);
    dir.set_last_modification_time(stamp)?;
    assert_eq!(dir.last_modification_time()?.to_millis(), stamp.to_millis());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&f, fs::Permissions::from_mode(0o400))?;
        f.set_last_modification_time(stamp)?;
        fs::set_permissions(&f, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    f.set_last_modification_time(stamp)?;
    assert_eq!(f.last_modification_time()?.to_millis(), stamp.to_millis());
    let next = dir.nonexistent_child_file("data", ".txt", true)?;
    assert_eq!(next.file_name(), "data (2).txt");
    let copy = root.child_file("copy");
    dir.copy_directory_to(&copy)?;
    let g = copy.child_file("data.txt");
    assert!(g.has_identical_content_to(&f)?);
    let alias = root.child_file("alias");
    fs::hard_link(&f, &alias)?;
    f.copy_file_to(&alias)?;
    assert_eq!(f.size()?, 8);
    g.replace_with_data(b"new")?;
    g.replace_with_file(&f)?;
    assert_eq!(f.load_file_as_data()?, b"new");
    dir.delete_recursively(false)?;
    assert!(!dir.exists()?);
    Ok(())
}

#[cfg(unix)]
#[test]
fn b2_links() -> Result<(), IoError> {
    use std::os::unix::fs::symlink;
    let root = &Temp::new("links").0;
    let file = root.child_file("outside/data");
    file.create()?;
    let dir = root.child_file("tree");
    dir.create_directory()?;
    let link = dir.child_file("link");
    symlink("../outside", &link)?;
    assert_eq!(link.linked_target()?, file.parent_directory());
    dir.delete_recursively(false)?;
    assert!(file.exists()?);
    dir.create_directory()?;
    symlink(".", &link)?;
    dir.delete_recursively(true)?;
    assert!(!dir.exists()?);
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn b2_trash() -> Result<(), IoError> {
    if let Some(dir) = std::env::var_os("SYRP_TEST_TRASH_CHILD") {
        let f = File::new(dir)?.child_file("space #");
        f.create()?;
        return f.move_to_trash();
    }
    let dir = &Temp::new("trash").0;
    assert!(
        std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "b2_trash"])
            .env("SYRP_TEST_TRASH_CHILD", dir.as_ref())
            .env("XDG_DATA_HOME", dir.as_ref())
            .status()?
            .success()
    );
    let info = fs::read_dir(dir.child_file("Trash/info"))?
        .next()
        .unwrap()?;
    assert!(fs::read_to_string(info.path())?.contains("space%20%23\nDeletionDate="));
    Ok(())
}
#[test]
fn b3_streams() -> Result<(), IoError> {
    let root = &Temp::new("streams").0;
    let f = root.child_file("sample");
    let error = FileInputStream::new(&f).err().unwrap();
    assert!(error.to_string().contains("sample"));
    f.replace_with_data(b"abc")?;
    let mut out = FileOutputStream::new(&f)?;
    assert_eq!(out.position(), 3);
    out.write_all(b"d")?;
    assert_eq!(f.load_file_as_data()?, b"abcd");
    out.set_position(0)?;
    out.write_all(b"xy")?;
    out.truncate()?;
    drop(out);
    f.sibling_file("other").replace_with_data(b"!")?;
    let src = FileInputSource::new(f);
    let mut s = src.create_input_stream()?;
    assert_eq!(s.total_length(), Some(2));
    s.set_position(1)?;
    assert_eq!(s.read_u8()?, b'y');
    assert_eq!(src.create_input_stream()?.read_u8()?, b'x');
    assert_eq!(src.create_input_stream_for("other")?.read_u8()?, b'!');
    Ok(())
}
#[test]
fn b2_reject_overlapping_trees() -> Result<(), IoError> {
    let root = &Temp::new("overlap").0;
    let src = root.child_file("src");
    let nested = src.child_file("src/item");
    nested.create()?;
    nested.replace_with_text("nested")?;
    let original = src.child_file("item");
    original.replace_with_text("original")?;
    assert!(src.copy_directory_to(root).is_err());
    assert_eq!(original.load_file_as_string()?, "original");
    assert!(!root.child_file("item").exists()?);
    assert!(src.copy_directory_to(&src.child_file("new")).is_err());
    assert!(!src.child_file("new").exists()?);
    Ok(())
}
#[test]
fn b3_case_hash() -> Result<(), IoError> {
    let file = File::from_cwd_relative("Sample.wav")?;
    let other = file.sibling_file("sample.wav");
    let hash = |f| FileInputSource::new(f).hash_code();
    assert_eq!(file == other, hash(file) == hash(other));
    Ok(())
}
