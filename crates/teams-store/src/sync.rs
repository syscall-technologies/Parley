//! Server → store synchronisation.
//!
//! The store lock is only taken around each (fast, local) SQLite call, never
//! across network requests, so UI threads reading the cache never stall.

use std::future::Future;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use teams_core::csa::Sidebar;
use teams_core::chat::{Message, MessagePage};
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
    // Best effort: names are cosmetic, so a failed batch (429, 5xx) must not fail the sync.
    for chunk in missing.chunks(mt::BATCH) {
        match mt::fetch_short_profiles(session, chunk).await {
            Ok(mut profiles) => {
                profiles.extend(placeholders(chunk, &profiles));
                lock(store).upsert_profiles(&profiles, now_ms())?;
            }
            Err(e) => log::warn!("profiles: {e}"),
        }
    }
    Ok(sidebar)
}

/// Empty profiles for MRIs the server didn't return (deleted or some guest users),
/// so they aren't requested again on every sync.
fn placeholders(asked: &[String], got: &[mt::Profile]) -> Vec<mt::Profile> {
    asked
        .iter()
        .filter(|mri| !got.iter().any(|p| p.mri.eq_ignore_ascii_case(mri)))
        .map(|mri| mt::Profile { mri: mri.clone(), ..Default::default() })
        .collect()
}

/// Brings a conversation up to date; returns how many messages were received.
///
/// First call loads the latest page. Later calls ask for messages since the
/// newest one fetched from the server (`startTime`) and page back until that window is exhausted.
pub async fn sync_messages(session: &Session, store: &Mutex<Store>, conv: &str) -> Result<usize> {
    let Some(newest) = synced_until(&lock(store), conv)? else {
        let page = chat::latest(session, conv, INITIAL_PAGE, 1).await?;
        lock(store).upsert_messages(conv, &page.messages)?;
        lock(store).set_cursors(conv, &Cursors { backward_link: page.metadata.backward_link })?;
        if let Some(top) = page.messages.iter().map(Message::arrival_ms).max() {
            set_synced(&lock(store), conv, top)?;
        }
        return Ok(page.messages.len());
    };
    let page = chat::latest(session, conv, INITIAL_PAGE, newest).await?;
    store_newer(store, conv, newest, page, |link| async move { chat::page(session, &link).await }).await
}

/// Stores the messages newer than `newest` from `page` and the pages behind it (`next`
/// follows a backward link). Past [`MAX_SYNC_PAGES`] the rest is left as a gap that
/// [`load_older`] fills before going further back.
async fn store_newer<F, Fut>(store: &Mutex<Store>, conv: &str, newest: i64, mut page: MessagePage, mut next: F) -> Result<usize>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = teams_core::Result<MessagePage>>,
{
    let (mut received, mut top) = (0, newest);
    for fetched in 1.. {
        let new: Vec<_> = page.messages.into_iter().filter(|m| m.arrival_ms() > newest).collect();
        top = new.iter().map(Message::arrival_ms).fold(top, i64::max);
        lock(store).upsert_messages(conv, &new)?;
        received += new.len();
        let Some(link) = page.metadata.backward_link.filter(|_| !new.is_empty()) else { break };
        if fetched == MAX_SYNC_PAGES {
            let mut gaps = gaps(&lock(store), conv)?;
            gaps.push(link);
            set_gaps(&lock(store), conv, &gaps)?;
            break;
        }
        page = next(link).await?;
    }
    set_synced(&lock(store), conv, top)?;
    Ok(received)
}

/// Newest message time fetched from the server. Live pushes are cached too but don't move it,
/// so the next sync still asks for what was missed before the first fetch or while Trouter was down.
fn synced_until(store: &Store, conv: &str) -> Result<Option<i64>> {
    if let Some(ms) = store.get_kv(&format!("synced:{conv}"))? {
        return Ok(ms.parse().ok());
    }
    // Caches from before this mark: their newest message, once the first fetch happened.
    if store.has_cursors(conv)? { store.newest_message_ms(conv) } else { Ok(None) }
}

fn set_synced(store: &Store, conv: &str, ms: i64) -> Result<()> {
    store.set_kv(&format!("synced:{conv}"), &ms.to_string())
}

/// Unfetched stretches of history left by capped syncs, oldest first, as backward links.
/// Their links keep the sync's `startTime`, so each ends where the cache resumes.
fn gaps(store: &Store, conv: &str) -> Result<Vec<String>> {
    Ok(store.get_kv(&format!("gaps:{conv}"))?.map(|j| serde_json::from_str(&j)).transpose()?.unwrap_or_default())
}

fn set_gaps(store: &Store, conv: &str, gaps: &[String]) -> Result<()> {
    store.set_kv(&format!("gaps:{conv}"), &serde_json::to_string(gaps)?)
}

/// Loads one page of older history; returns 0 once the beginning is reached.
/// Gaps left by capped syncs are filled first (newest gap first).
pub async fn load_older(session: &Session, store: &Mutex<Store>, conv: &str) -> Result<usize> {
    let mut gaps = gaps(&lock(store), conv)?;
    if let Some(link) = gaps.pop() {
        let page = chat::page(session, &link).await?;
        lock(store).upsert_messages(conv, &page.messages)?;
        gaps.extend(page.metadata.backward_link);
        set_gaps(&lock(store), conv, &gaps)?;
        if !page.messages.is_empty() {
            return Ok(page.messages.len());
        }
    }
    let mut cursors = lock(store).cursors(conv)?;
    let Some(link) = cursors.backward_link.take() else { return Ok(0) };
    let page = chat::page(session, &link).await?;
    lock(store).upsert_messages(conv, &page.messages)?;
    cursors.backward_link = page.metadata.backward_link;
    lock(store).set_cursors(conv, &cursors)?;
    Ok(page.messages.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use teams_core::chat::PageMetadata;

    fn page(ids: std::ops::Range<i64>, link: Option<String>) -> MessagePage {
        let messages = ids.rev().map(|id| Message { id: id.to_string(), ..Default::default() }).collect();
        MessagePage { messages, metadata: PageMetadata { backward_link: link } }
    }

    #[test]
    fn unreturned_profiles_get_placeholders() {
        let asked = ["8:orgid:a".to_string(), "8:orgid:gone".to_string()];
        let got = [mt::Profile { mri: "8:orgid:A".into(), display_name: Some("A".into()), ..Default::default() }];
        let ph = placeholders(&asked, &got);
        assert_eq!(ph.len(), 1);
        assert_eq!((ph[0].mri.as_str(), ph[0].display_name.as_ref()), ("8:orgid:gone", None));
        let mut store = Store::open_in_memory().unwrap();
        store.upsert_profiles(&ph, 0).unwrap();
        assert_eq!(store.missing_profiles(["8:orgid:gone"]).unwrap(), Vec::<String>::new());
    }

    /// 1,100 new messages: the newest 1,000 are stored and the rest is left as a gap for scroll-back.
    #[tokio::test]
    async fn capped_sync_leaves_a_gap_for_scroll_back() {
        let store = Mutex::new(Store::open_in_memory().unwrap());
        let newest = 1000;
        // Page n (0 = newest) holds ids 2100-50(n+1) .. 2100-50n; its backward link is page n+1.
        let at = |n: i64| page(2100 - 50 * (n + 1)..2100 - 50 * n, Some((n + 1).to_string()));
        let received = store_newer(&store, "c", newest, at(0), |link| async move { Ok(at(link.parse().unwrap())) }).await.unwrap();
        assert_eq!(received, 1000);
        assert_eq!(gaps(&store.lock().unwrap(), "c").unwrap(), ["20"]);
        // Up to date: no gap.
        let received = store_newer(&store, "d", newest, page(1001..1003, Some("x".into())), |_| async { Ok(page(990..1001, None)) }).await.unwrap();
        assert_eq!(received, 2);
        assert!(gaps(&store.lock().unwrap(), "d").unwrap().is_empty());
    }

    /// A push after an outage is cached but must not hide the messages missed before it.
    #[tokio::test]
    async fn pushes_dont_move_the_sync_mark() {
        let store = Mutex::new(Store::open_in_memory().unwrap());
        lock(&store).set_cursors("c", &Cursors::default()).unwrap();
        set_synced(&lock(&store), "c", 1000).unwrap();
        lock(&store).upsert_messages("c", &page(1500..1501, None).messages).unwrap();
        assert_eq!(synced_until(&lock(&store), "c").unwrap(), Some(1000));
        let received = store_newer(&store, "c", 1000, page(1001..1600, None), |_| async { Ok(page(0..0, None)) }).await.unwrap();
        assert_eq!(received, 599);
        assert_eq!(synced_until(&lock(&store), "c").unwrap(), Some(1599));
        // Caches from before the mark fall back to the newest message once synced, else a first fetch.
        lock(&store).upsert_messages("old", &page(7..8, None).messages).unwrap();
        assert_eq!(synced_until(&lock(&store), "old").unwrap(), None);
        lock(&store).set_cursors("old", &Cursors::default()).unwrap();
        assert_eq!(synced_until(&lock(&store), "old").unwrap(), Some(7));
    }
}
