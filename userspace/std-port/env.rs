pub use super::common::Env;
use crate::collections::BTreeMap;
use crate::ffi::{OsStr, OsString};
use crate::io;
use crate::sync::Mutex;

static ENV: Mutex<BTreeMap<OsString, OsString>> = Mutex::new(BTreeMap::new());

pub fn env() -> Env {
    let vars = ENV.lock().unwrap();
    Env::new(
        vars.iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    )
}

pub fn getenv(key: &OsStr) -> Option<OsString> {
    ENV.lock().unwrap().get(key).cloned()
}

fn validate_key(key: &OsStr) -> io::Result<()> {
    if key.is_empty()
        || key
            .as_encoded_bytes()
            .iter()
            .any(|&byte| matches!(byte, 0 | b'='))
    {
        return Err(io::const_error!(
            io::ErrorKind::InvalidInput,
            "invalid environment variable name"
        ));
    }
    Ok(())
}

pub unsafe fn setenv(key: &OsStr, value: &OsStr) -> io::Result<()> {
    validate_key(key)?;
    if value.as_encoded_bytes().contains(&0) {
        return Err(io::const_error!(
            io::ErrorKind::InvalidInput,
            "invalid environment variable value"
        ));
    }
    ENV.lock()
        .unwrap()
        .insert(key.to_os_string(), value.to_os_string());
    Ok(())
}

pub unsafe fn unsetenv(key: &OsStr) -> io::Result<()> {
    validate_key(key)?;
    ENV.lock().unwrap().remove(key);
    Ok(())
}
