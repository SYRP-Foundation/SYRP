//! WP-1.1-04 B4: special locations and the working directory.
use syrp_io::{File, IoError, SpecialLocation::*};

const ALL: [syrp_io::SpecialLocation; 15] = [
    UserHome,
    UserDocuments,
    UserDesktop,
    UserMusic,
    UserMovies,
    UserPictures,
    UserApplicationData,
    CommonApplicationData,
    CommonDocuments,
    TempDirectory,
    CurrentExecutable,
    CurrentApplication,
    InvokedExecutable,
    HostApplication,
    GlobalApplications,
];

#[test]
fn b4_every_location_is_absolute() -> Result<(), IoError> {
    for location in ALL {
        let file = File::special_location(location)?;
        assert!(
            file.full_path_name().is_absolute(),
            "{location:?}: {file:?}"
        );
    }
    Ok(())
}

#[test]
fn b4_home_matches_the_environment() -> Result<(), IoError> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let expected = std::env::var_os(name).expect("the test runner sets a home directory");
    assert_eq!(File::special_location(UserHome)?, File::new(expected)?);
    Ok(())
}

#[test]
fn b4_temp_directory_is_writable() -> Result<(), IoError> {
    let probe = File::special_location(TempDirectory)?
        .child_file(format!("syrp-b4-probe-{}", std::process::id()));
    probe.replace_with_text("x")?;
    assert_eq!(probe.load_file_as_string()?, "x");
    probe.delete_file()
}

#[test]
fn b4_executables_are_this_test_program() -> Result<(), IoError> {
    let program = File::new(std::env::current_exe()?)?;
    for location in [
        CurrentExecutable,
        CurrentApplication,
        InvokedExecutable,
        HostApplication,
    ] {
        let found = File::special_location(location)?;
        assert!(
            same_file::is_same_file(&found, &program)?,
            "{location:?}: {found:?}"
        );
    }
    Ok(())
}

/// Runs in a child process, because the working directory belongs to the whole process.
#[test]
fn b4_working_directory_round_trip() -> Result<(), IoError> {
    if std::env::var_os("SYRP_TEST_CWD_CHILD").is_none() {
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "b4_working_directory_round_trip"])
            .env("SYRP_TEST_CWD_CHILD", "1")
            .status()?;
        assert!(status.success());
        return Ok(());
    }
    let temp = File::special_location(TempDirectory)?;
    temp.set_as_current_working_directory()?;
    // The system may report the directory by another name, such as /private/tmp on macOS.
    let now = File::current_working_directory()?;
    assert!(same_file::is_same_file(&now, &temp)?);
    let error = temp
        .child_file("syrp-missing")
        .set_as_current_working_directory();
    assert!(error.unwrap_err().to_string().contains("syrp-missing"));
    Ok(())
}

/// Runs in a child process with a private home, a lying `argv[0]` and an XDG setup.
#[cfg(target_os = "linux")]
#[test]
fn b4_linux_xdg_directories() -> Result<(), IoError> {
    use std::os::unix::process::CommandExt;
    const NAME: &str = "b4_linux_xdg_directories";
    let special = |l| File::special_location(l);
    if let Some(home) = std::env::var_os("SYRP_TEST_XDG_CHILD") {
        let home = File::new(home)?;
        assert_eq!(special(UserHome)?, home);
        assert_eq!(special(UserMusic)?, home.child_file("Tunes"));
        assert_eq!(special(UserMovies)?, home.child_file("Videos"));
        assert_eq!(special(CommonDocuments)?, File::new("/srv/share")?);
        assert_eq!(special(UserApplicationData)?, home.child_file("cfg"));
        // The relative entry is not allowed by the specification.
        assert_eq!(special(CommonApplicationData)?, File::new("/etc/one")?);
        // argv[0] names another program. Only InvokedExecutable believes it.
        assert_eq!(special(InvokedExecutable)?, File::new("/bin/sh")?);
        let program = File::new(std::env::current_exe()?)?;
        assert_eq!(special(CurrentExecutable)?, program);
        assert_eq!(special(HostApplication)?, program);
        return Ok(());
    }
    let home = special(TempDirectory)?.child_file(format!("syrp-xdg-{}", std::process::id()));
    let config = home.child_file("cfg");
    config.create_directory()?;
    config
        .child_file("user-dirs.dirs")
        .replace_with_text("XDG_MUSIC_DIR=\"$HOME/Tunes\"\nXDG_PUBLICSHARE_DIR=\"/srv/share\"\n")?;
    let status = std::process::Command::new(std::env::current_exe()?)
        .arg0("/bin/sh")
        .args(["--exact", NAME])
        .env("SYRP_TEST_XDG_CHILD", home.full_path_name())
        .env("HOME", home.full_path_name())
        .env("XDG_CONFIG_HOME", config.full_path_name())
        .env("XDG_CONFIG_DIRS", "relative:/etc/one:/etc/two")
        .status()?;
    home.delete_recursively(false)?;
    assert!(status.success());
    Ok(())
}
