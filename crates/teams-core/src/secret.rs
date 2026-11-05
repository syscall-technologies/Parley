//! Storage for the session secret (refresh token + account info).
//!
//! Release builds use the native OS credential store via `keyring`, whose
//! macOS keychain ACL trusts only the (signed) app that created the item.
//!
//! macOS debug builds go through Apple's `/usr/bin/security` tool instead:
//! every rebuild changes our binary's ad-hoc signature, which would make the
//! keychain prompt for the login password on each run. Items created by
//! `security` trust that stable, Apple-signed tool. The secret is passed on
//! stdin (`security -i`), never on the command line.

use crate::Result;

pub(crate) const SERVICE: &str = if cfg!(debug_assertions) { "parley-dev" } else { "parley" };
// Single account for now; multi-account will key entries by user oid.
const ACCOUNT: &str = "default";

#[cfg(all(target_os = "macos", debug_assertions))]
mod imp {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use super::ACCOUNT;
    use crate::{Error, Result};

    const SECURITY: &str = "/usr/bin/security";
    /// `security` exit status for "item not found".
    const NOT_FOUND: i32 = 44;

    fn failed(what: &str, out: &std::process::Output) -> Error {
        Error::Other(format!("security {what}: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }

    pub fn load(service: &str) -> Result<Option<String>> {
        let out = Command::new(SECURITY)
            .args(["find-generic-password", "-s", service, "-a", ACCOUNT, "-w"])
            .output()
            .map_err(|e| Error::Other(e.to_string()))?;
        match out.status.code() {
            Some(0) => Ok(Some(String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string())),
            Some(NOT_FOUND) => Ok(None),
            _ => Err(failed("find-generic-password", &out)),
        }
    }

    pub fn save(service: &str, secret: &str) -> Result<()> {
        let hex: String = secret.bytes().map(|b| format!("{b:02x}")).collect();
        let mut child = Command::new(SECURITY)
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Error::Other(e.to_string()))?;
        let cmd = format!("add-generic-password -U -s {service} -a {ACCOUNT} -X {hex}\n");
        child.stdin.take().unwrap().write_all(cmd.as_bytes()).map_err(|e| Error::Other(e.to_string()))?;
        let out = child.wait_with_output().map_err(|e| Error::Other(e.to_string()))?;
        // `security -i` exits 0 even when a command fails; errors show on stderr.
        if !out.status.success() || !out.stderr.is_empty() {
            return Err(failed("add-generic-password", &out));
        }
        Ok(())
    }

    pub fn delete(service: &str) -> Result<()> {
        let out = Command::new(SECURITY)
            .args(["delete-generic-password", "-s", service, "-a", ACCOUNT])
            .output()
            .map_err(|e| Error::Other(e.to_string()))?;
        match out.status.code() {
            Some(0) | Some(NOT_FOUND) => Ok(()),
            _ => Err(failed("delete-generic-password", &out)),
        }
    }
}

#[cfg(not(all(target_os = "macos", debug_assertions)))]
mod imp {
    use super::ACCOUNT;
    use crate::Result;

    fn entry(service: &str) -> Result<keyring::Entry> {
        Ok(keyring::Entry::new(service, ACCOUNT)?)
    }

    pub fn load(service: &str) -> Result<Option<String>> {
        match entry(service)?.get_password() {
            Ok(s) => Ok(Some(s)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(service: &str, secret: &str) -> Result<()> {
        Ok(entry(service)?.set_password(secret)?)
    }

    pub fn delete(service: &str) -> Result<()> {
        match entry(service)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

pub fn load() -> Result<Option<String>> {
    imp::load(SERVICE)
}

pub fn save(secret: &str) -> Result<()> {
    imp::save(SERVICE, secret)
}

pub fn delete() -> Result<()> {
    imp::delete(SERVICE)
}

// The same, for any service (the rename migration and its test).
pub(crate) use imp::{delete as delete_in, load as load_from, save as save_to};

/// Whether `service` has an item, without reading the secret: no Keychain prompt even
/// for an item another app created (the migration's dry run).
#[cfg(target_os = "macos")]
pub(crate) fn exists(service: &str) -> Result<bool> {
    let out = std::process::Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", service, "-a", ACCOUNT])
        .output()
        .map_err(|e| crate::Error::Other(e.to_string()))?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(44) => Ok(false),
        _ => Err(crate::Error::Other(format!("security find-generic-password: {}", String::from_utf8_lossy(&out.stderr).trim()))),
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn exists(service: &str) -> Result<bool> {
    Ok(imp::load(service)?.is_some())
}
