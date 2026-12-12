//! Share links, MakeCode's project API, and the rules for redownloading games.

use crate::store::Game;
use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;
use std::time::Duration;

pub const ARCADE: &str = "https://arcade.makecode.com";

static GAME_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[/=#?])(_[A-Za-z0-9]{8,16}|S?\d{5}-\d{5}-\d{5}-\d{5})(?:$|[/?#&])").unwrap()
});

/// Accepts a share link (makecode.com/_xxx, arcade.makecode.com/12345-...), a ---run URL, or
/// a bare id. `S12345-...` ids are persistent shares: their content changes when the author
/// updates the game, which is what "Redownload games" picks up.
pub fn parse_game_id(input: &str) -> Option<String> {
    GAME_ID.captures(input.trim()).map(|c| c[1].to_string())
}

pub fn run_url(id: &str) -> String {
    format!("{ARCADE}/---run?id={}", url_encode(id))
}

pub fn text_url(id: &str) -> String {
    format!("{ARCADE}/api/{}/text", url_encode(id))
}

pub fn meta_url(id: &str) -> String {
    format!("{ARCADE}/api/{}", url_encode(id))
}

fn url_encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

#[derive(Clone, Debug, Deserialize, Default)]
pub struct ProjectMeta {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub target: String,
}

/// What MakeCode said about a game.
#[derive(Clone, Debug)]
pub enum Lookup {
    Found(ProjectMeta),
    /// MakeCode answered, and the game isn't there (deleted, or no longer shared).
    Missing,
    /// No answer: offline, timeout, or a server error. Says nothing about the game.
    Unreachable(String),
}

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("ArcadePlayer/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .build()
        .expect("http client")
}

pub async fn lookup(client: &reqwest::Client, id: &str) -> Lookup {
    match client.get(meta_url(id)).send().await {
        Err(e) => Lookup::Unreachable(e.to_string()),
        Ok(res) if matches!(res.status().as_u16(), 404 | 410) => Lookup::Missing,
        Ok(res) if !res.status().is_success() => Lookup::Unreachable(format!("MakeCode returned {}", res.status())),
        Ok(res) => match res.json::<ProjectMeta>().await {
            Ok(meta) => Lookup::Found(meta),
            Err(e) => Lookup::Unreachable(e.to_string()),
        },
    }
}

/// What a redownload did to one game.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RefreshResult {
    /// Found on MakeCode: its files are downloaded again.
    Updated,
    /// Gone from MakeCode. Kept, with its saved files, and still playable offline.
    KeptMissing,
    /// MakeCode couldn't be reached; nothing changed.
    Skipped,
    /// A game added from a file: nothing to download.
    Local,
}

/// Applies a lookup to a game. Never removes anything: a game MakeCode no longer has keeps
/// its entry and saved files, and is only marked `missingSince`.
pub fn apply_lookup(game: &mut Game, lookup: &Lookup, now: &str) -> RefreshResult {
    if game.is_local() {
        return RefreshResult::Local;
    }
    match lookup {
        Lookup::Found(meta) => {
            if !meta.name.trim().is_empty() {
                game.title = meta.name.clone();
            }
            game.description = meta.description.clone();
            game.missing_since = None;
            game.refreshed_at = Some(now.to_string());
            RefreshResult::Updated
        }
        Lookup::Missing => {
            if game.missing_since.is_none() {
                game.missing_since = Some(now.to_string());
            }
            RefreshResult::KeptMissing
        }
        Lookup::Unreachable(_) => RefreshResult::Skipped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_share_links() {
        assert_eq!(parse_game_id("https://makecode.com/_DLxgpzWtWgkc").as_deref(), Some("_DLxgpzWtWgkc"));
        assert_eq!(
            parse_game_id("https://arcade.makecode.com/33433-94119-69965-93942").as_deref(),
            Some("33433-94119-69965-93942")
        );
        assert_eq!(
            parse_game_id("https://arcade.makecode.com/---run?id=S12345-12345-12345-12345&x=1").as_deref(),
            Some("S12345-12345-12345-12345")
        );
        assert_eq!(parse_game_id(" _DLxgpzWtWgkc ").as_deref(), Some("_DLxgpzWtWgkc"));
        assert_eq!(parse_game_id("https://example.com/hello"), None);
        assert_eq!(parse_game_id("_short"), None);
    }

    #[test]
    fn missing_games_are_kept() {
        let mut g = Game { id: "_abcdefgh1".into(), title: "Mine".into(), cached_at: Some("t0".into()), ..Default::default() };
        assert_eq!(apply_lookup(&mut g, &Lookup::Missing, "t1"), RefreshResult::KeptMissing);
        assert_eq!(g.missing_since.as_deref(), Some("t1"));
        assert_eq!(g.title, "Mine");
        assert_eq!(g.cached_at.as_deref(), Some("t0"));
        // A second miss keeps the first date.
        apply_lookup(&mut g, &Lookup::Missing, "t2");
        assert_eq!(g.missing_since.as_deref(), Some("t1"));
        // Offline says nothing either way.
        assert_eq!(apply_lookup(&mut g, &Lookup::Unreachable("x".into()), "t3"), RefreshResult::Skipped);
        assert_eq!(g.missing_since.as_deref(), Some("t1"));
        // Back on MakeCode: cleared, and renamed to its current name.
        let meta = ProjectMeta { name: "New name".into(), ..Default::default() };
        assert_eq!(apply_lookup(&mut g, &Lookup::Found(meta), "t4"), RefreshResult::Updated);
        assert_eq!((g.missing_since, g.title.as_str(), g.refreshed_at.as_deref()), (None, "New name", Some("t4")));
    }

    #[test]
    fn local_games_are_left_alone() {
        let mut g = Game { id: "local-0123456789".into(), kind: Some("local".into()), ..Default::default() };
        assert_eq!(apply_lookup(&mut g, &Lookup::Missing, "t"), RefreshResult::Local);
        assert_eq!(g.missing_since, None);
    }
}
