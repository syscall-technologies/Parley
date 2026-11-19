//! One-time move from the msteams-rework names to Parley's (renamed 2026-11-05). The app and
//! the probe run it first thing, before anything opens the cache or the Keychain. It can go
//! once every install has started Parley (docs/rename-parley.md).

use std::path::PathBuf;

use crate::{Error, Result, secret};

/// What to do with one item (Keychain entry or folder), from whether the old and new exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The new one is there (migrated before, or Parley made it): leave everything alone.
    Nothing,
    /// Only the old one: move it.
    Migrate,
    /// Neither: a first start, nothing to move.
    Fresh,
}

pub fn decide(old: bool, new: bool) -> Step {
    match (old, new) {
        (_, true) => Step::Nothing,
        (true, false) => Step::Migrate,
        (false, false) => Step::Fresh,
    }
}

/// The old and new names. `real()` for the app; the tests use throwaway ones.
pub struct Plan {
    pub old_service: String,
    pub new_service: String,
    /// ~/Library/Application Support/<name>: cache.sqlite (with the settings) and dev-meeting.json.
    pub old_data: PathBuf,
    pub new_data: PathBuf,
    /// ~/Library/Caches/msteams-rework (avatars): only a cache, deleted.
    pub old_cache: PathBuf,
}

impl Plan {
    pub fn real() -> Self {
        let old_service = if cfg!(debug_assertions) { "msteams-rework-dev" } else { "msteams-rework" };
        let data = dirs::data_dir().unwrap_or_else(std::env::temp_dir);
        Self {
            old_service: old_service.into(),
            new_service: secret::SERVICE.into(),
            old_data: data.join("msteams-rework"),
            new_data: crate::data_dir(),
            old_cache: dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("msteams-rework"),
        }
    }
}

/// Runs the migration, or with `dry_run` only says what it would do. One line per item;
/// a failed item is reported and the others still run.
pub fn run(plan: &Plan, dry_run: bool) -> Vec<String> {
    [("Keychain", keychain(plan, dry_run)), ("App Support", data(plan, dry_run)), ("Caches", cache(plan, dry_run))]
        .into_iter()
        .map(|(what, r)| format!("{what}: {}", r.unwrap_or_else(|e| format!("failed: {e}"))))
        .collect()
}

fn keychain(plan: &Plan, dry_run: bool) -> Result<String> {
    let (old, new) = (plan.old_service.as_str(), plan.new_service.as_str());
    // Existence only: reading the old item is what makes macOS ask (another app created it).
    let has_new = secret::exists(new)?;
    Ok(match decide(!has_new && secret::exists(old)?, has_new) {
        Step::Nothing => format!("{new} present, nothing to do"),
        Step::Fresh => format!("neither {old} nor {new}, fresh start"),
        Step::Migrate if dry_run => format!("would copy {old} to {new}, then delete {old}"),
        Step::Migrate => {
            let value = secret::load_from(old)?.ok_or_else(|| Error::Other(format!("{old} vanished")))?;
            secret::save_to(new, &value)?;
            // The old item is the only copy until the new one reads back the same.
            if secret::load_from(new)?.as_deref() != Some(value.as_str()) {
                return Err(Error::Other(format!("{new} did not read back; {old} kept")));
            }
            secret::delete_in(old)?;
            format!("moved {old} to {new}")
        }
    })
}

fn data(plan: &Plan, dry_run: bool) -> Result<String> {
    let (old, new) = (&plan.old_data, &plan.new_data);
    let io = |e: std::io::Error| Error::Other(e.to_string());
    Ok(match decide(old.exists(), new.exists()) {
        Step::Nothing if old.exists() => format!("{} present; {} left as it is", new.display(), old.display()),
        Step::Nothing => format!("{} present, nothing to do", new.display()),
        Step::Fresh => format!("neither {} nor {}, fresh start", old.display(), new.display()),
        Step::Migrate if dry_run => format!("would move {} to {}", old.display(), new.display()),
        Step::Migrate => {
            if let Some(parent) = new.parent() {
                std::fs::create_dir_all(parent).map_err(io)?;
            }
            // A rename, never a copy: the cache and its WAL move together, once.
            std::fs::rename(old, new).map_err(io)?;
            format!("moved {} to {}", old.display(), new.display())
        }
    })
}

fn cache(plan: &Plan, dry_run: bool) -> Result<String> {
    let old = &plan.old_cache;
    Ok(if !old.exists() {
        format!("no {}", old.display())
    } else if dry_run {
        format!("would delete {}", old.display())
    } else {
        std::fs::remove_dir_all(old).map_err(|e| Error::Other(e.to_string()))?;
        format!("deleted {}", old.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision() {
        assert_eq!(decide(false, true), Step::Nothing);
        assert_eq!(decide(true, true), Step::Nothing);
        assert_eq!(decide(true, false), Step::Migrate);
        assert_eq!(decide(false, false), Step::Fresh);
    }

    fn temp_plan(tag: &str) -> Plan {
        let root = std::env::temp_dir().join(format!("parley-migrate-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let tag = format!("parley-migtest-{tag}-{}", std::process::id());
        Plan {
            old_service: format!("{tag}-old"),
            new_service: format!("{tag}-new"),
            old_data: root.join("Application Support/msteams-rework"),
            new_data: root.join("Application Support/Parley"),
            old_cache: root.join("Caches/msteams-rework"),
        }
    }

    fn fill_old(plan: &Plan) {
        std::fs::create_dir_all(plan.old_cache.join("avatars")).unwrap();
        std::fs::create_dir_all(&plan.old_data).unwrap();
        std::fs::write(plan.old_data.join("cache.sqlite"), "db").unwrap();
        std::fs::write(plan.old_data.join("dev-meeting.json"), "{}").unwrap();
    }

    #[test]
    fn folders_move_once() {
        let plan = temp_plan("dirs");
        fill_old(&plan);
        assert_eq!(data(&plan, true).unwrap(), format!("would move {} to {}", plan.old_data.display(), plan.new_data.display()));
        assert!(plan.old_data.exists() && !plan.new_data.exists());

        assert!(data(&plan, false).unwrap().starts_with("moved"));
        assert!(cache(&plan, false).unwrap().starts_with("deleted"));
        assert!(!plan.old_data.exists() && !plan.old_cache.exists());
        assert_eq!(std::fs::read_to_string(plan.new_data.join("cache.sqlite")).unwrap(), "db");
        assert!(plan.new_data.join("dev-meeting.json").exists());

        // The next start: nothing left to do.
        assert!(data(&plan, false).unwrap().ends_with("present, nothing to do"));
        assert!(cache(&plan, false).unwrap().starts_with("no "));
        let _ = std::fs::remove_dir_all(plan.old_data.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn fresh_start_creates_nothing() {
        let plan = temp_plan("fresh");
        assert!(data(&plan, false).unwrap().starts_with("neither"));
        assert!(!plan.new_data.exists());
    }

    /// The whole run against throwaway Keychain items and folders (writes to the login
    /// Keychain, so not by default): `cargo test -p teams-core migrate -- --ignored`, and with
    /// `--release` for the `keyring` path that release builds use.
    #[test]
    #[ignore]
    fn end_to_end() {
        let plan = temp_plan("e2e");
        fill_old(&plan);
        secret::save_to(&plan.old_service, "refresh-token-and-account").unwrap();

        let dry = run(&plan, true);
        eprintln!("dry run: {dry:#?}");
        assert!(dry[0].starts_with("Keychain: would copy"));
        assert!(secret::exists(&plan.old_service).unwrap() && !secret::exists(&plan.new_service).unwrap());
        assert!(plan.old_data.exists() && plan.old_cache.exists());

        let done = run(&plan, false);
        eprintln!("run: {done:#?}");
        assert!(done.iter().all(|l| !l.contains("failed")), "{done:?}");
        assert_eq!(secret::load_from(&plan.new_service).unwrap().as_deref(), Some("refresh-token-and-account"));
        assert!(!secret::exists(&plan.old_service).unwrap());
        assert!(!plan.old_data.exists() && !plan.old_cache.exists());
        assert!(plan.new_data.join("cache.sqlite").exists());

        let again = run(&plan, false);
        eprintln!("second start: {again:#?}");
        assert!(again[0].ends_with("present, nothing to do") && again[1].ends_with("present, nothing to do"));

        secret::delete_in(&plan.new_service).unwrap();
        let _ = std::fs::remove_dir_all(plan.old_data.parent().unwrap().parent().unwrap());
    }
}
