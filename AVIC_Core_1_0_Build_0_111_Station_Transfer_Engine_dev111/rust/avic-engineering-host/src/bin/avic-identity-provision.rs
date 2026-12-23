//! Offline, one-time bootstrap for the first AVIC installation administrator.
//!
//! The password is accepted only from piped stdin so it is not exposed in argv
//! or echoed by an interactive terminal. Stop Engineering Host before running.

use avic_security_core::identity_store::IdentityStore;
use std::{
    env,
    error::Error,
    io::{self, ErrorKind, IsTerminal, Read},
    path::PathBuf,
};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() != 6 {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "usage: avic-identity-provision <identity-store-path> <installation-id> <user-id> <username> <display-name> <timestamp-rfc3339>; pipe the initial password on stdin",
        )
        .into());
    }

    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "password must be piped from a secret provider; interactive terminal input is disabled",
        )
        .into());
    }
    let mut password = String::new();
    stdin.lock().read_to_string(&mut password)?;
    while password.ends_with('\n') || password.ends_with('\r') {
        password.pop();
    }
    if password.is_empty() {
        return Err(io::Error::new(ErrorKind::InvalidInput, "password input is empty").into());
    }

    let identity_path = PathBuf::from(&args[0]);
    let parent = identity_path.parent().ok_or_else(|| {
        io::Error::new(ErrorKind::InvalidInput, "identity store path must have a parent directory")
    })?;
    let metadata = std::fs::metadata(parent)?;
    if !metadata.is_dir() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "identity store parent must be a directory",
        )
        .into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "identity store parent directory must not grant group or other access",
            )
            .into());
        }
    }

    let store = IdentityStore::open(identity_path)?;
    let provisioned = store.bootstrap_first_system_administrator(
        &args[2],
        &args[3],
        &args[4],
        &password,
        &args[1],
        &args[5],
    );
    // SAFETY: zero bytes are valid UTF-8, so the String invariant remains valid.
    unsafe {
        password.as_mut_vec().fill(0);
    }
    password.clear();
    let user = provisioned?;
    println!(
        "Provisioned first system administrator '{}' for installation '{}'.",
        user.user_id, args[1]
    );
    Ok(())
}
