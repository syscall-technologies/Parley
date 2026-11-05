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

/// Client for [`fetch_public`]: https only, and every hop (redirects included) must
/// resolve to a public address, so a sender's `<img src>` can't make us probe the
/// recipient's LAN or localhost.
fn public_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("parley/", env!("CARGO_PKG_VERSION")))
        .timeout(crate::session::HTTP_TIMEOUT)
        .connect_timeout(std::time::Duration::from_secs(10))
        .https_only(true)
        .dns_resolver(std::sync::Arc::new(PublicResolver))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10 {
                attempt.error("too many redirects")
            } else if let Err(e) = check_public_url(attempt.url()) {
                attempt.error(e)
            } else {
                attempt.follow()
            }
        }))
        .build()
        .expect("http client")
}

/// Resolves like the system resolver, then drops non-public addresses.
struct PublicResolver;

impl reqwest::dns::Resolve for PublicResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = tokio::task::spawn_blocking(move || {
                std::net::ToSocketAddrs::to_socket_addrs(&(host.as_str(), 0)).map(|a| a.collect::<Vec<_>>())
            })
            .await??;
            let public: Vec<_> = addrs.into_iter().filter(|a| is_public_ip(a.ip())).collect();
            if public.is_empty() {
                return Err("host resolves to no public address".into());
            }
            Ok(Box::new(public.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// https with a host that isn't a non-public IP literal (IP literals skip the resolver).
fn check_public_url(url: &url::Url) -> std::result::Result<(), String> {
    if url.scheme() != "https" {
        return Err(format!("refusing non-https image url {url}"));
    }
    let ip = match url.host() {
        Some(url::Host::Ipv4(ip)) => std::net::IpAddr::V4(ip),
        Some(url::Host::Ipv6(ip)) => std::net::IpAddr::V6(ip),
        Some(url::Host::Domain(_)) => return Ok(()),
        None => return Err("image url without host".into()),
    };
    if is_public_ip(ip) { Ok(()) } else { Err(format!("refusing image url on non-public address {ip}")) }
}

fn is_public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || a == 0
                || (a == 100 && (64..128).contains(&b)) // CGNAT 100.64/10
                || a >= 240)
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ip(v4.into());
            }
            let first = v6.segments()[0];
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (first & 0xffc0) == 0xfe80) // link-local fe80::/10
        }
    }
}

/// Downloads a public (non-AMS) image, e.g. a GIF from Giphy, without any
/// Teams credentials, on a dedicated client restricted to public https hosts.
/// Refuses bodies larger than `max_bytes`.
pub async fn fetch_public(url: &str, max_bytes: usize) -> Result<Vec<u8>> {
    static HTTP: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    let parsed = url::Url::parse(url).map_err(|e| Error::Other(e.to_string()))?;
    check_public_url(&parsed).map_err(Error::Other)?;
    let resp = HTTP.get_or_init(public_http_client).get(parsed).send().await?;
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

    #[test]
    fn public_ip_classifier() {
        for ip in ["127.0.0.1", "10.0.0.1", "172.16.5.5", "192.168.1.1", "169.254.169.254", "0.0.0.0", "100.64.0.1",
            "255.255.255.255", "::1", "::", "fd00::1", "fe80::1", "::ffff:127.0.0.1", "::ffff:10.0.0.1"]
        {
            assert!(!is_public_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "151.101.1.1", "2606:4700::1111", "::ffff:8.8.8.8"] {
            assert!(is_public_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn fetch_public_rejects_http_and_private_targets() {
        for url in ["http://media.giphy.com/x.gif", "https://127.0.0.1/x.png", "https://10.0.0.1/x.png",
            "https://[::1]/x.png", "https://169.254.169.254/latest", "https://[fd00::1]/x.png", "file:///etc/passwd"]
        {
            let err = fetch_public(url, 1 << 20).await.unwrap_err().to_string();
            assert!(err.contains("refusing"), "{url}: {err}");
        }
        assert!(check_public_url(&url::Url::parse("https://media.giphy.com/x.gif").unwrap()).is_ok());
    }
}
