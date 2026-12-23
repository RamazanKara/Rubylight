//! Covers a person chooses in the console: what SteamGridDB has for a name, asked with the saved
//! key at once, and the chosen one saved as a PNG. Unlike the passes, which look for one cover by
//! themselves, this asks only while somebody searches. Only a 429's wait holds it back.

use super::{Http, Web, answered, api_key, download, key_refused, slow_down, with_pace};
use crate::state::Shared;
use anyhow::{Result, bail};
use butterpollo_session::steamgriddb::{
    self as sgdb,
    choices::{Cover, Game},
};
use serde::Serialize;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// What the picker looks for.
#[derive(Debug, Default)]
pub struct Search {
    pub name: String,
    /// The app's Steam game, which finds the right one of several with one name.
    pub steam: Option<u32>,
    /// A game of the last answer: only its covers are asked for.
    pub game: Option<u64>,
    /// The page of its covers, the first being 0.
    pub page: u32,
}

/// What the picker shows.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Choices {
    /// Whether a key is saved. Without one nothing is asked.
    pub key: bool,
    /// The games the name found; empty when the search named one.
    pub games: Vec<Game>,
    /// The game whose covers these are.
    pub game: Option<u64>,
    pub covers: Vec<Cover>,
    /// Another page follows.
    pub more: bool,
}

pub fn find(h: &Shared, search: &Search) -> Result<Choices> {
    find_with(h, &Web, search)
}

pub(super) fn find_with(h: &Shared, http: &dyn Http, search: &Search) -> Result<Choices> {
    let Some(key) = api_key(h) else {
        return Ok(Choices::default());
    };
    let mut found = Choices {
        key: true,
        game: search.game,
        ..Choices::default()
    };
    if search.game.is_none() {
        if let Some(appid) = search.steam
            && let Some(body) = ask(h, http, &key, &sgdb::choices::steam_game_url(appid))?
        {
            found.games.extend(sgdb::choices::steam_game(&body));
        }
        if let Some(url) = sgdb::search_url(&search.name)
            && let Some(body) = ask(h, http, &key, &url)?
        {
            let named = sgdb::matching_game(&body, &search.name);
            let first = found.games.first().map(|game| game.id);
            let mut games = sgdb::choices::games(&body);
            games.retain(|game| Some(game.id) != first);
            found.game = first
                .or(named.filter(|id| games.iter().any(|game| game.id == *id)))
                .or(games.first().map(|game| game.id));
            found.games.extend(games);
        } else {
            found.game = found.games.first().map(|game| game.id);
        }
    }
    if let Some(game) = found.game
        && let Some(body) = ask(h, http, &key, &sgdb::choices::covers_url(game, search.page))?
    {
        (found.covers, found.more) = sgdb::choices::covers(&body);
    }
    Ok(found)
}

/// The cover at `url` as `<name>.png` among the profile's covers.
pub fn save(h: &Shared, name: &str, url: &str) -> Result<PathBuf> {
    download(&Web, &h.directory.join("covers"), name, url)
}

/// One API request somebody waits for. `None` for a 404: SteamGridDB has nothing there.
fn ask(h: &Shared, http: &dyn Http, key: &str, url: &str) -> Result<Option<Vec<u8>>> {
    let wait = with_pace(h, |pace| {
        // A pause without a backoff is not SteamGridDB's wish: the person may try again.
        (pace.backoff > Duration::ZERO)
            .then(|| pace.paused_until?.checked_duration_since(Instant::now()))
            .flatten()
    });
    if let Some(wait) = wait {
        bail!("{}", later(wait));
    }
    let reply = http.get(url, Some(key))?;
    match reply.status {
        200..=299 => {
            answered(h);
            // This key works, whatever its last request ended with.
            with_pace(h, |pace| pace.refused = None);
            Ok(Some(reply.body))
        }
        404 => Ok(None),
        401 => {
            key_refused(h, key);
            bail!(
                "SteamGridDB refused the API key. Paste a current key under Settings › Games › Covers."
            )
        }
        429 => bail!("{}", later(slow_down(h, &reply))),
        status => bail!("SteamGridDB answered with error {status}. Try again later."),
    }
}

fn later(wait: Duration) -> String {
    let minutes = wait.as_secs().div_ceil(60).max(1);
    format!("SteamGridDB asked for fewer requests. Try again in {minutes} min.")
}
