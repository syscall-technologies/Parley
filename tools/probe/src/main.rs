//! Exercises teams-core against a real account, without the GUI.
//!
//!     probe login [--device]   sign in (webview, or device code)
//!     probe whoami             show account, skypetoken and service hosts
//!     probe logout             forget the stored session

mod login;

use std::time::Instant;

use teams_core::auth::{self, Pkce, Redirect};
use teams_core::session::{Session, http_client};
use teams_core::{Error, Result};

fn main() {
    env_logger::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let res = match args.first().map(String::as_str) {
        Some("login") if args.get(1).is_some_and(|a| a == "--device") => rt.block_on(device_login()),
        // The webview must run on the main thread, outside the tokio runtime.
        Some("login") => webview_login(&rt),
        Some("whoami") => rt.block_on(whoami()),
        Some("logout") => Session::logout().map(|()| println!("logged out")),
        _ => {
            eprintln!("usage: probe login [--device] | whoami | logout");
            std::process::exit(2);
        }
    };
    if let Err(e) = res {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn webview_login(rt: &tokio::runtime::Runtime) -> Result<()> {
    let pkce = Pkce::new();
    let code = match login::webview_login(&auth::authorize_url(&pkce)) {
        Some(Redirect::Code(code)) => code,
        Some(Redirect::Error(e)) => return Err(e),
        None => return Err(Error::Other("login window closed".into())),
    };
    let http = http_client();
    let grant = rt.block_on(auth::exchange_code(&http, &code, &pkce))?;
    let session = Session::from_grant(http, grant)?;
    rt.block_on(print_whoami(&session))
}

async fn device_login() -> Result<()> {
    let http = http_client();
    let dc = auth::device_code_start(&http).await?;
    println!("{}", dc.message);
    let grant = auth::device_code_poll(&http, &dc).await?;
    let session = Session::from_grant(http, grant)?;
    print_whoami(&session).await
}

async fn whoami() -> Result<()> {
    print_whoami(&Session::restore(http_client())?).await
}

async fn print_whoami(session: &Session) -> Result<()> {
    let account = session.account().await;
    println!("user      {} <{}>", account.name, account.upn);
    println!("tenant    {}", account.tenant);
    println!("oid       {}", account.oid);

    let skype = session.skype_token().await?;
    let ttl = skype.expires_at.saturating_duration_since(Instant::now());
    println!("skype     ok, expires in {} min, region {}", ttl.as_secs() / 60, skype.region);
    let chat = skype.gtms("chatService").unwrap_or("?");
    println!("chat host {chat}");
    let mut keys: Vec<_> = skype.region_gtms.keys().map(String::as_str).collect();
    keys.sort();
    println!("gtms keys {}", keys.join(", "));

    // Smoke test: the skypetoken is accepted by chatsvc.
    let resp = session
        .http()
        .get(format!("{chat}/v1/users/ME/properties"))
        .header("Authentication", format!("skypetoken={}", skype.token))
        .send()
        .await?;
    println!("chatsvc   GET /v1/users/ME/properties -> {}", resp.status());

    // FOCI: the same refresh token works for other audiences.
    for scope in [auth::scope::CHATSVCAGG, auth::scope::PRESENCE, auth::scope::GRAPH] {
        let ok = session.access_token(scope).await.map(|_| "ok".to_string()).unwrap_or_else(|e| e.to_string());
        println!("token     {scope} -> {ok}");
    }
    Ok(())
}
