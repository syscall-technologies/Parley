//! A logged-in account: refresh token in the OS credential store (see `secret`),
//! access tokens cached in memory.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::auth::{self, AccessToken, Grant, IdClaims};
use crate::authz::{self, SkypeToken};
use crate::{Error, Result, secret};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub tenant: String,
    pub oid: String,
    pub name: String,
    pub upn: String,
    refresh_token: String,
}

pub struct Session {
    http: reqwest::Client,
    account: Mutex<Account>,
    access: Mutex<HashMap<&'static str, AccessToken>>,
    skype: Mutex<Option<SkypeToken>>,
}

fn save_account(account: &Account) -> Result<()> {
    secret::save(&serde_json::to_string(account)?)
}

/// A captive portal or a half-open connection after sleep may never answer;
/// without a limit a stalled token refresh would block every request.
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("parley/", env!("CARGO_PKG_VERSION")))
        .timeout(HTTP_TIMEOUT)
        .connect_timeout(Duration::from_secs(10))
        .build()
        .expect("http client")
}

impl Session {
    /// Builds a session from a fresh interactive grant and persists it.
    pub fn from_grant(http: reqwest::Client, grant: Grant) -> Result<Self> {
        let refresh_token = grant.refresh_token.ok_or(Error::Other("no refresh token in grant".into()))?;
        let IdClaims { tid, oid, name, preferred_username } =
            grant.claims.ok_or(Error::Other("no id_token in grant".into()))?;
        let account = Account { tenant: tid, oid, name, upn: preferred_username, refresh_token };
        let session = Self::new(http, account);
        session.access.try_lock().unwrap().insert(auth::scope::SKYPE, grant.access);
        session.persist_blocking()?;
        Ok(session)
    }

    /// Restores the session saved in the keychain, if any.
    pub fn restore(http: reqwest::Client) -> Result<Self> {
        let raw = secret::load()?.ok_or(Error::NotLoggedIn)?;
        Ok(Self::new(http, serde_json::from_str(&raw)?))
    }

    pub fn logout() -> Result<()> {
        secret::delete()
    }

    fn new(http: reqwest::Client, account: Account) -> Self {
        Self {
            http,
            account: Mutex::new(account),
            access: Mutex::default(),
            skype: Mutex::default(),
        }
    }

    fn persist_blocking(&self) -> Result<()> {
        save_account(&self.account.try_lock().unwrap())
    }


    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub async fn account(&self) -> Account {
        self.account.lock().await.clone()
    }

    /// Access token for one of `auth::scope::*`, refreshed when close to expiry.
    pub async fn access_token(&self, scope: &'static str) -> Result<String> {
        let mut access = self.access.lock().await;
        if let Some(t) = access.get(scope).filter(|t| t.is_fresh()) {
            return Ok(t.token.clone());
        }
        let mut account = self.account.lock().await;
        let grant = auth::refresh(&self.http, &account.tenant, &account.refresh_token, scope).await?;
        if let Some(rt) = grant.refresh_token.filter(|rt| *rt != account.refresh_token) {
            account.refresh_token = rt;
            // A locked Keychain or a denied prompt must not throw away a valid token;
            // the old refresh token stays usable for a while, and the next refresh retries.
            if let Err(e) = save_account(&account) {
                log::warn!("could not save the rotated refresh token: {e}");
            }
        }
        let token = grant.access.token.clone();
        access.insert(scope, grant.access);
        Ok(token)
    }

    pub async fn skype_token(&self) -> Result<SkypeToken> {
        let mut skype = self.skype.lock().await;
        if let Some(t) = skype.as_ref().filter(|t| t.is_fresh()) {
            return Ok(t.clone());
        }
        let spaces = self.access_token(auth::scope::SKYPE).await?;
        let t = authz::authz(&self.http, &spaces).await?;
        *skype = Some(t.clone());
        Ok(t)
    }
}

/// Kept in the data folder across a sign-out: not account data.
const KEEP_ON_SIGN_OUT: &[&str] = &["dev-meeting.json"];

/// Signing out: the stored session, then the local data that came with it. `real()` for the
/// app; the tests use a throwaway service and folders.
pub struct SignOut {
    pub service: String,
    /// ~/Library/Application Support/Parley: the cache; only `KEEP_ON_SIGN_OUT` stays.
    pub data_dir: PathBuf,
    /// ~/Library/Caches/Parley (avatars): deleted.
    pub cache_dir: PathBuf,
}

impl SignOut {
    pub fn real() -> Self {
        Self {
            service: secret::SERVICE.into(),
            data_dir: crate::data_dir(),
            cache_dir: dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join(crate::APP_DIR),
        }
    }

    /// The Keychain item first (what signs us out), then the files; a missing one is fine.
    /// Whoever has the cache open must have closed it.
    pub fn run(&self) -> Result<()> {
        secret::delete_in(&self.service)?;
        self.wipe().map_err(|e| Error::Other(format!("could not delete the local data: {e}")))
    }

    fn wipe(&self) -> std::io::Result<()> {
        match std::fs::read_dir(&self.data_dir) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry?;
                    if KEEP_ON_SIGN_OUT.iter().any(|k| entry.file_name() == *k) {
                        continue;
                    }
                    if entry.file_type()?.is_dir() { std::fs::remove_dir_all(entry.path())? } else { std::fs::remove_file(entry.path())? }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        match std::fs::remove_dir_all(&self.cache_dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that accepts the connection but never answers must not hang the client.
    #[tokio::test(start_paused = true)]
    async fn http_client_times_out() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        // Never accepted: the kernel completes the handshake, nobody ever replies.
        let result = tokio::time::timeout(HTTP_TIMEOUT * 4, http_client().get(url).send()).await;
        assert!(result.expect("request hung past the client timeout").unwrap_err().is_timeout());
        drop(listener);
    }

    fn temp_sign_out(tag: &str) -> SignOut {
        let root = std::env::temp_dir().join(format!("parley-signout-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        SignOut {
            service: format!("parley-signouttest-{tag}-{}", std::process::id()),
            data_dir: root.join("Application Support/Parley"),
            cache_dir: root.join("Caches/Parley"),
        }
    }

    #[test]
    fn wipe_keeps_only_the_dev_meeting() {
        let out = temp_sign_out("wipe");
        std::fs::create_dir_all(out.cache_dir.join("avatars")).unwrap();
        std::fs::write(out.cache_dir.join("avatars/abc.png"), "png").unwrap();
        std::fs::create_dir_all(out.data_dir.join("sub")).unwrap();
        for f in ["cache.sqlite", "cache.sqlite-wal", "cache.sqlite-shm", "sub/x", "dev-meeting.json"] {
            std::fs::write(out.data_dir.join(f), "x").unwrap();
        }
        out.wipe().unwrap();
        let left: Vec<_> = std::fs::read_dir(&out.data_dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["dev-meeting.json"]);
        assert!(!out.cache_dir.exists());
        // Again, with nothing left to delete (or never created).
        out.wipe().unwrap();
        temp_sign_out("never").wipe().unwrap();
        let _ = std::fs::remove_dir_all(out.data_dir.parent().unwrap().parent().unwrap());
    }

    /// A fake session in a throwaway Keychain item, signed out, then gone (writes to the login
    /// Keychain, so not by default): `cargo test -p teams-core sign_out -- --ignored`.
    #[test]
    #[ignore]
    fn sign_out_end_to_end() {
        let out = temp_sign_out("e2e");
        let account = Account { tenant: "t".into(), oid: "o".into(), name: "Fake".into(), upn: "fake@example.com".into(), refresh_token: "not-a-token".into() };
        secret::save_to(&out.service, &serde_json::to_string(&account).unwrap()).unwrap();
        std::fs::create_dir_all(&out.data_dir).unwrap();
        std::fs::write(out.data_dir.join("cache.sqlite"), "db").unwrap();
        assert!(secret::load_from(&out.service).unwrap().is_some());

        out.run().unwrap();
        assert_eq!(secret::load_from(&out.service).unwrap(), None);
        assert!(!out.data_dir.join("cache.sqlite").exists());
        out.run().unwrap(); // signed out already: nothing to do, no error
        let _ = std::fs::remove_dir_all(out.data_dir.parent().unwrap().parent().unwrap());
    }
}
