//! AMS (Async Media Service): inline images and custom emoji.

use crate::{Error, Result, Session};

/// AMS rejects uploads (HTTP 400 "platform id could not be created") unless the
/// request carries the web client's identifying headers.
const AMS_USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36";
const CLIENT_VERSION: &str = "1415/26100212018";

fn ams_headers(req: reqwest::RequestBuilder, auth: &str, cv: &str) -> reqwest::RequestBuilder {
    req.header("Authorization", auth)
        .header("User-Agent", AMS_USER_AGENT)
        .header("x-ms-client-version", CLIENT_VERSION)
        .header("x-ms-migration", "True")
        .header("x-ms-test-user", "False")
        .header("ms-cv", cv)
}

/// Downloads an AMS object view (e.g. `.../v1/objects/{id}/views/imgo`).
/// AMS wants `Authorization: skype_token <token>`, unlike chatsvc.
pub async fn fetch(session: &Session, url: &str) -> Result<Vec<u8>> {
    if !is_ams_url(url) {
        return Err(Error::Other("not an AMS url".into()));
    }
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
/// [`fetch`] sends the skype token, so only https URLs on AMS hosts qualify.
pub fn is_ams_url(url: &str) -> bool {
    let Ok(url) = url::Url::parse(url) else { return false };
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|h| h.ends_with(".asyncgw.teams.microsoft.com") || h.ends_with(".asm.skype.com"))
}

/// An uploaded inline image, ready to reference from message HTML.
pub struct UploadedImage {
    pub id: String,
    /// `…/views/imgo` URL to put in `<img src>`.
    pub view_url: String,
}

/// Uploads an image readable by members of `conversation_id` (web client flow:
/// create the object, then PUT the bytes to `content/imgpsh`).
pub async fn upload_image(session: &Session, conversation_id: &str, bytes: Vec<u8>, filename: &str) -> Result<UploadedImage> {
    let skype = session.skype_token().await?;
    let base = skype
        .gtms("amsV2")
        .or_else(|| skype.gtms("ams"))
        .ok_or(Error::Other("no AMS host in regionGtms".into()))?
        .to_string();
    let auth = format!("skype_token {}", skype.token);
    let cv = crate::trouter::uuid_v4();
    let resp = ams_headers(session.http().post(format!("{base}/v1/objects/")), &auth, &cv)
        .header("x-ams-post-sharing-mode", "Inline")
        .json(&serde_json::json!({
            "type": "pish/image",
            "permissions": {conversation_id: ["read"]},
            "sharingMode": "Inline",
            "filename": filename,
        }))
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("ams create", status.as_u16(), resp.text().await?));
    }
    #[derive(serde::Deserialize)]
    struct Created {
        id: String,
    }
    let id = resp.json::<Created>().await?.id;
    let resp = ams_headers(session.http().put(format!("{base}/v1/objects/{id}/content/imgpsh")), &auth, &cv)
        .header("content-type", "application/octet-stream")
        .body(bytes)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("ams upload", status.as_u16(), resp.text().await?));
    }
    Ok(UploadedImage { view_url: format!("{base}/v1/objects/{id}/views/imgo"), id })
}

/// Message HTML for an uploaded image (attributes as the web client sends them).
pub fn image_html(img: &UploadedImage, width: u32, height: u32) -> String {
    format!(
        r#"<p><img src="{url}" itemtype="http://schema.skype.com/AMSImage" itemscope="png" width="{width}" height="{height}" alt="image" id="{id}" itemid="{id}" href="{url}" target-src="{url}"></p>"#,
        url = img.view_url,
        id = img.id
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ams_url_needs_https_and_ams_host() {
        assert!(is_ams_url("https://eu-api.asm.skype.com/v1/objects/0-weu-d1-x/views/imgo"));
        assert!(is_ams_url("https://eu-prod.asyncgw.teams.microsoft.com/v1/objects/0-x/views/imgo"));
        assert!(!is_ams_url("https://evil.example/.asm.skype.com/x.png"));
        assert!(!is_ams_url("https://evil.example/?u=.asyncgw.teams.microsoft.com/"));
        assert!(!is_ams_url("https://asm.skype.com.evil.example/x.png"));
        assert!(!is_ams_url("http://eu-api.asm.skype.com/v1/objects/x/views/imgo"));
        assert!(!is_ams_url("not a url"));
    }
}
