//! Model-independent access to the keyboard profile from Android settings.

use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

use anyhow::{Context, Result, ensure};
use chime_core::{ChimeConfig, UserSyncSnapshot};
use chime_lexicon::UserStore;
use serde_json::{Map, Value};
use toml::Table;

use crate::SESSION;

pub(super) static CONFIG_ACCESS: Mutex<()> = Mutex::new(());

const SETTINGS: &[&str] = &[
    "scheme",
    "fuzzy",
    "pangu_spacing",
    "chinese_punctuation",
    "date_time_shortcuts",
    "normalize_variants",
    "emoji_suggestions",
    "kaomoji_suggestions",
];

const FUZZY_FIELDS: &[&str] = &[
    "z_zh",
    "c_ch",
    "s_sh",
    "n_l",
    "f_h",
    "r_l",
    "an_ang",
    "en_eng",
    "in_ing",
    "ian_iang",
    "uan_uang",
    "ue_ve",
    "fuzzy_penalty",
];

pub(super) fn profile(root: &Path) -> PathBuf {
    root.join("profile")
}

fn read_config(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(config) => Ok(Some(config)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn settings_json(config: &ChimeConfig) -> Result<Vec<u8>> {
    let mut fields = serde_json::to_value(config)?;
    fields
        .as_object_mut()
        .context("configuration object")?
        .retain(|key, _| SETTINGS.contains(&key.as_str()));
    Ok(serde_json::to_vec(&fields)?)
}

fn patch_config(path: &Path, raw: Option<&str>, payload: &[u8]) -> Result<ChimeConfig> {
    let updates: Map<String, Value> = serde_json::from_slice(payload)?;
    let changes_penalty = updates
        .get("fuzzy")
        .is_some_and(|fuzzy| fuzzy.get("fuzzy_penalty").is_some());
    let mut data: Table = raw.map(str::parse).transpose()?.unwrap_or_default();
    for (key, value) in updates {
        ensure!(SETTINGS.contains(&key.as_str()), "unknown setting");
        if key == "fuzzy" {
            let fuzzy = data
                .entry(key)
                .or_insert_with(|| toml::Value::Table(Table::new()))
                .as_table_mut()
                .context("fuzzy config table")?;
            for (key, value) in value.as_object().context("fuzzy patch object")? {
                ensure!(
                    FUZZY_FIELDS.contains(&key.as_str()),
                    "unknown fuzzy setting"
                );
                fuzzy.insert(key.clone(), toml::Value::try_from(value)?);
            }
        } else {
            data.insert(key, toml::Value::try_from(value)?);
        }
    }
    let config = ChimeConfig::from_toml_str(&toml::to_string_pretty(&data)?)?;
    if changes_penalty
        && let Some(fuzzy) = data.get_mut("fuzzy").and_then(toml::Value::as_table_mut)
        && let Some(penalty) = fuzzy.get_mut("fuzzy_penalty")
    {
        *penalty = toml::Value::Float(f64::from(config.fuzzy.fuzzy_penalty));
    }

    let parent = path.parent().context("profile directory")?;
    fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(toml::to_string_pretty(&data)?.as_bytes())?;
    temporary.as_file().sync_all()?;
    temporary.persist(path)?;
    Ok(config)
}

fn open_store(root: &Path) -> Result<UserStore> {
    let dir = profile(root);
    fs::create_dir_all(&dir)?;
    Ok(UserStore::open_sqlite(&dir.join("user_store.db"))?)
}

pub(super) fn request(root: &Path, operation: i32, payload: &[u8]) -> Result<Vec<u8>> {
    match operation {
        0 | 1 => {
            let _guard = CONFIG_ACCESS
                .lock()
                .map_err(|_| anyhow::anyhow!("config lock"))?;
            let path = profile(root).join("config.toml");
            let raw = read_config(&path)?;
            let config = if operation == 1 {
                patch_config(&path, raw.as_deref(), payload)?
            } else if let Some(raw) = raw {
                ChimeConfig::from_toml_str(&raw)?
            } else {
                ChimeConfig::default()
            };
            settings_json(&config)
        }
        2 => Ok(serde_json::to_vec(
            &open_store(root)?.export_sync_snapshot(),
        )?),
        3 => {
            let payload = payload.strip_prefix(b"\xef\xbb\xbf").unwrap_or(payload);
            let snapshot: UserSyncSnapshot = serde_json::from_slice(payload)?;
            ensure!(snapshot.version == 1, "unsupported snapshot version");
            let sqlite_max = i64::MAX.cast_unsigned();
            ensure!(
                snapshot.cleared_before_epoch <= sqlite_max
                    && snapshot
                        .habits
                        .iter()
                        .all(|habit| habit.last_used_secs <= sqlite_max
                            && habit.commit_count <= sqlite_max)
                    && snapshot
                        .user_bigrams
                        .iter()
                        .all(|bigram| bigram.last_used_secs <= sqlite_max),
                "snapshot value exceeds SQLite integer range"
            );
            let report = open_store(root)?.import_sync_snapshot(snapshot)?;
            Ok(serde_json::to_vec(&report)?)
        }
        4 => {
            SESSION.with_borrow_mut(|slot| {
                if let Some(session) = slot {
                    session.reload_profile(root)?;
                }
                Ok::<_, anyhow::Error>(())
            })?;
            Ok(b"{}".to_vec())
        }
        _ => anyhow::bail!("unknown settings operation"),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn settings_patch_preserves_existing_values_and_rejects_invalid_updates() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = profile(dir.path()).join("config.toml");
        let defaults: Value = serde_json::from_slice(&request(dir.path(), 0, b"")?)?;
        assert_eq!(defaults["scheme"], "full");
        assert!(!path.exists());
        fs::create_dir_all(profile(dir.path()))?;
        fs::write(
            &path,
            "page_size = 8\nsome_future_setting = true\n[fuzzy]\nn_l = true\n",
        )?;

        let values: Value = serde_json::from_slice(&request(
            dir.path(),
            1,
            br#"{"scheme":"microsoft","fuzzy":{"z_zh":true},"pangu_spacing":false}"#,
        )?)?;
        assert_eq!(values["scheme"], "microsoft");
        assert_eq!(values["fuzzy"]["z_zh"], true);
        assert_eq!(values["fuzzy"]["n_l"], true);
        assert_eq!(values["pangu_spacing"], false);
        assert!(values.get("page_size").is_none());
        let persisted = fs::read_to_string(&path)?;
        let table: Table = persisted.parse()?;
        assert_eq!(table["page_size"].as_integer(), Some(8));
        assert_eq!(table["some_future_setting"].as_bool(), Some(true));
        assert_eq!(request(dir.path(), 0, b"")?, serde_json::to_vec(&values)?);

        for patch in [
            br#"{"scheme":"unknown"}"#.as_slice(),
            br#"{"fuzzy":{"z_zh":1}}"#,
            br#"{"fuzzy":{"unknown":true}}"#,
            br#"{"pangu_spacing":null}"#,
            br#"{"page_size":9}"#,
        ] {
            assert!(request(dir.path(), 1, patch).is_err());
            assert_eq!(fs::read_to_string(&path)?, persisted);
        }
        Ok(())
    }

    #[test]
    fn sync_round_trips_unicode_and_validates_before_opening_store() -> Result<()> {
        let source = tempfile::tempdir()?;
        let target = tempfile::tempdir()?;
        let mut snapshot = json!({
            "version": 2,
            "exported_at_secs": 1,
            "habits": [{
                "reading": "ceshi",
                "surface": "测试𠮷",
                "weight": 0.75,
                "last_used_secs": 1,
                "commit_count": 3
            }]
        });
        assert!(request(source.path(), 3, b"{").is_err());
        assert!(request(source.path(), 3, &serde_json::to_vec(&snapshot)?).is_err());
        assert!(!profile(source.path()).exists());
        snapshot["version"] = json!(1);
        request(source.path(), 3, &serde_json::to_vec(&snapshot)?)?;
        let exported = request(source.path(), 2, b"")?;
        let report: Value = serde_json::from_slice(&request(target.path(), 3, &exported)?)?;
        assert_eq!(report["habits_merged"], 1);
        request(target.path(), 3, &exported)?;
        let round_trip: Value = serde_json::from_slice(&request(target.path(), 2, b"")?)?;
        assert_eq!(round_trip["habits"], snapshot["habits"]);
        Ok(())
    }
}
