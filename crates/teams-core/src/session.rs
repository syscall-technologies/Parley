//! A logged-in account: refresh token in the OS keychain, access tokens cached in memory.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::auth::{self, AccessToken, Grant, IdClaims};
use crate::authz::{self, SkypeToken};
use crate::{Error, Result};

const KEYCHAIN_SERVICE: &str = "msteams-rework";
// Single account for now; multi-account will key entries by user oid.
const KEYCHAIN_USER: &str = "default";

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

fn keychain() -> Result<keyring::Entry> {
    Ok(keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_USER)?)
}

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("msteams-rework/", env!("CARGO_PKG_VERSION")))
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
        let raw = match keychain()?.get_password() {
            Ok(raw) => raw,
            Err(keyring::Error::NoEntry) => return Err(Error::NotLoggedIn),
            Err(e) => return Err(e.into()),
        };
        Ok(Self::new(http, serde_json::from_str(&raw)?))
    }

    pub fn logout() -> Result<()> {
        match keychain()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.into()),
        }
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
        let account = self.account.try_lock().unwrap();
        keychain()?.set_password(&serde_json::to_string(&*account)?)?;
        Ok(())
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
            keychain()?.set_password(&serde_json::to_string(&*account)?)?;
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
