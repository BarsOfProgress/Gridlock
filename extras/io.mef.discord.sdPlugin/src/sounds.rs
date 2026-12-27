use crate::rpc::Rpc;
use anyhow::{Context, Result};
use serde_json::{Value as V, json};
use std::{collections::BTreeMap, env, fs, path::PathBuf};

fn folder() -> Option<PathBuf> {
    env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
}
fn counts() -> BTreeMap<String, u64> {
    let Some(dir) = folder() else {
        return Default::default();
    };
    ["gridlock-discord", "discord-phoenix-deck"]
        .into_iter()
        .find_map(|name| {
            serde_json::from_slice(&fs::read(dir.join(name).join("usage.json")).ok()?).ok()
        })
        .unwrap_or_default()
}
pub fn record(id: &str) {
    let Some(root) = folder() else { return };
    let dir = root.join("gridlock-discord");
    let mut data = counts();
    let count = data.entry(id.to_string()).or_default();
    *count = count.saturating_add(1);
    let temp = dir.join("usage.tmp");
    if let Err(e) = fs::create_dir_all(&dir)
        .and_then(|_| fs::write(&temp, json!(data).to_string()))
        .and_then(|_| fs::rename(temp, dir.join("usage.json")))
    {
        eprintln!("Sound history: {e}");
    }
}
pub fn list(r: &mut Rpc) -> Result<V> {
    let response = r.call("GET_SOUNDBOARD_SOUNDS", json!({}))?;
    let sounds = response.as_array().context("Sound list unavailable")?;
    let servers = r.call("GET_GUILDS", json!({})).unwrap_or_default();
    let guilds: Vec<_> = servers["guilds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| sounds.iter().any(|s| s["guild_id"] == g["id"]))
        .map(|g| json!({"id":g["id"],"name":g["name"],"icon_url":g["icon_url"]}))
        .collect();
    let mut used: Vec<_> = counts()
        .into_iter()
        .filter(|(id, _)| sounds.iter().any(|s| s["sound_id"] == *id))
        .collect();
    used.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let frequent: Vec<_> = used.into_iter().take(6).map(|(id, _)| id).collect();
    Ok(json!({"list":"sound","sounds":sounds,"guilds":guilds,"frequent":frequent}))
}
