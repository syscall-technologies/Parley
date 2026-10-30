//! AMS (Async Media Service): inline images and custom emoji.

use crate::{Error, Result, Session};

/// Downloads an AMS object view (e.g. `.../v1/objects/{id}/views/imgo`).
/// AMS wants `Authorization: skype_token <token>`, unlike chatsvc.
pub async fn fetch(session: &Session, url: &str) -> Result<Vec<u8>> {
    let skype = session.skype_token().await?;
    let resp = session
        .http()
        .get(url)
        .header("Authorization", format!("skype_token {}", skype.token))
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("ams", status.as_u16(), String::new()));
    }
    Ok(resp.bytes().await?.to_vec())
}

/// True for URLs served by AMS (they need [`fetch`]; plain image loading gets 401).
pub fn is_ams_url(url: &str) -> bool {
    url.contains(".asyncgw.teams.microsoft.com/") || url.contains(".asm.skype.com/")
}
