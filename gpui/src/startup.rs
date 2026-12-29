//! Windows sign-in is a per-user choice, never imported from a profile backup.
use std::{env, io, path::Path};
use winreg::{RegKey, enums::*};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "NexSSH";

fn command(exe: &Path) -> io::Result<String> {
    let path = exe.to_str().ok_or(io::ErrorKind::InvalidData)?;
    Ok(format!("\"{path}\" --autostart"))
}

fn registered(key: &RegKey, expected: &str) -> io::Result<bool> {
    match key.get_value::<String, _>(NAME) {
        Ok(value) => Ok(value.eq_ignore_ascii_case(expected)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn enabled() -> io::Result<bool> {
    is_enabled(&RegKey::predef(HKEY_CURRENT_USER))
}

fn is_enabled(root: &RegKey) -> io::Result<bool> {
    match root.open_subkey_with_flags(RUN, KEY_QUERY_VALUE) {
        Ok(key) => registered(&key, &command(&env::current_exe()?)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn set(enabled: bool) -> io::Result<()> {
    configure(&RegKey::predef(HKEY_CURRENT_USER), enabled)
}

fn configure(root: &RegKey, enabled: bool) -> io::Result<()> {
    let expected = command(&env::current_exe()?)?;
    if enabled {
        let (key, _) = root.create_subkey_with_flags(RUN, KEY_SET_VALUE)?;
        key.set_value(NAME, &expected)
    } else {
        let key = match root.open_subkey_with_flags(RUN, KEY_QUERY_VALUE | KEY_SET_VALUE) {
            Ok(key) => key,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if registered(&key, &expected)? {
            key.delete_value(NAME)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_registration_is_reversible_and_specific_to_this_copy() -> io::Result<()> {
        // Use a private file-backed hive. Never touch the user's startup list in tests.
        let dir = tempfile::tempdir()?;
        let root = RegKey::load_app_key(dir.path().join("test.dat"), true)?;
        assert!(!is_enabled(&root)?);
        configure(&root, true)?;
        assert!(is_enabled(&root)?);
        configure(&root, false)?;
        assert!(!is_enabled(&root)?);
        let key = root.open_subkey_with_flags(RUN, KEY_QUERY_VALUE | KEY_SET_VALUE)?;
        key.set_value(NAME, &"other copy")?;
        configure(&root, false)?;
        assert_eq!(key.get_value::<String, _>(NAME)?, "other copy");
        Ok(())
    }

    #[test]
    fn quotes_the_entire_program_path() {
        assert_eq!(
            command(Path::new(r"C:\Мои программы\NexSSH.exe")).unwrap(),
            r#""C:\Мои программы\NexSSH.exe" --autostart"#
        );
    }
}
