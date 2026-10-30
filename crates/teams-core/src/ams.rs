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

/// Downloads a public (non-AMS) image, e.g. a GIF from Giphy, without any
/// Teams credentials. Refuses bodies larger than `max_bytes`.
pub async fn fetch_public(http: &reqwest::Client, url: &str, max_bytes: usize) -> Result<Vec<u8>> {
    let resp = http.get(url).send().await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("image", status.as_u16(), String::new()));
    }
    if resp.content_length().is_some_and(|n| n as usize > max_bytes) {
        return Err(Error::Other(format!("image larger than {max_bytes} bytes")));
    }
    let bytes = resp.bytes().await?;
    if bytes.len() > max_bytes {
        return Err(Error::Other(format!("image larger than {max_bytes} bytes")));
    }
    Ok(bytes.to_vec())
}

/// True for URLs served by AMS (they need [`fetch`]; plain image loading gets 401).
pub fn is_ams_url(url: &str) -> bool {
    url.contains(".asyncgw.teams.microsoft.com/") || url.contains(".asm.skype.com/")
}
