//! Server → store synchronisation.
//!
//! The store lock is only taken around each (fast, local) SQLite call, never
//! across network requests, so UI threads reading the cache never stall.

use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use teams_core::csa::Sidebar;
use teams_core::{Session, chat, csa, mt};

use crate::{Cursors, Result, Store};

/// First load of a conversation fetches this many messages; older ones load on scroll.
pub const INITIAL_PAGE: u32 = 50;
/// Safety cap on pages per incremental sync (each page is at most INITIAL_PAGE messages).
const MAX_SYNC_PAGES: usize = 20;

fn lock(store: &Mutex<Store>) -> MutexGuard<'_, Store> {
    store.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Refreshes teams/channels/chats and fetches missing member profiles.
pub async fn sync_sidebar(session: &Session, store: &Mutex<Store>) -> Result<Sidebar> {
    let sidebar = csa::sidebar(session).await?;
    lock(store).save_sidebar(&sidebar)?;
    let mris = sidebar.chats.iter().flat_map(|c| c.members.iter().map(|m| m.mri.as_str()));
    let missing = lock(store).missing_profiles(mris)?;
    if !missing.is_empty() {
        let profiles = mt::fetch_short_profiles(session, &missing).await?;
        lock(store).upsert_profiles(&profiles, now_ms())?;
    }
    Ok(sidebar)
}

/// Brings a conversation up to date; returns how many messages were received.
///
/// First call loads the latest page. Later calls ask for messages since the
/// newest cached one (`startTime`) and page back until that window is exhausted.
pub async fn sync_messages(session: &Session, store: &Mutex<Store>, conv: &str) -> Result<usize> {
    let Some(newest) = lock(store).newest_message_ms(conv)? else {
        let page = chat::latest(session, conv, INITIAL_PAGE, 1).await?;
        lock(store).upsert_messages(conv, &page.messages)?;
        lock(store).set_cursors(conv, &Cursors { backward_link: page.metadata.backward_link })?;
        return Ok(page.messages.len());
    };
    let mut page = chat::latest(session, conv, INITIAL_PAGE, newest).await?;
    let mut received = 0;
    for _ in 0..MAX_SYNC_PAGES {
        let new: Vec<_> = page.messages.into_iter().filter(|m| m.arrival_ms() > newest).collect();
        lock(store).upsert_messages(conv, &new)?;
        received += new.len();
        match page.metadata.backward_link {
            Some(link) if !new.is_empty() => page = chat::page(session, &link).await?,
            _ => break,
        }
    }
    Ok(received)
}

/// Loads one page of older history; returns 0 once the beginning is reached.
pub async fn load_older(session: &Session, store: &Mutex<Store>, conv: &str) -> Result<usize> {
    let mut cursors = lock(store).cursors(conv)?;
    let Some(link) = cursors.backward_link.take() else { return Ok(0) };
    let page = chat::page(session, &link).await?;
    lock(store).upsert_messages(conv, &page.messages)?;
    cursors.backward_link = page.metadata.backward_link;
    lock(store).set_cursors(conv, &cursors)?;
    Ok(page.messages.len())
}
