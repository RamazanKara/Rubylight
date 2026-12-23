//! What the console's cover picker asks SteamGridDB for and shows: the games a name finds and one
//! game's covers, a page at a time, for a person to choose from.

use super::{API, data, steamgriddb_image};
use serde::Serialize;
use serde_json::Value;

/// Covers in one page: the most SteamGridDB gives.
pub const PAGE: u32 = 50;
/// Games a search shows. A name like "Desktop" finds more than anybody reads.
const GAMES: usize = 8;

/// A game to show covers of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Game {
    pub id: u64,
    pub name: String,
    /// The year it came out, which tells two games of one name apart.
    pub year: Option<i64>,
}

/// One cover to choose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Cover {
    pub id: u64,
    /// The image the PC gets when it is chosen.
    pub url: String,
    /// A small copy of it for the list.
    pub thumb: String,
    /// Who made it, by their name on SteamGridDB.
    pub author: Option<String>,
}

/// SteamGridDB's own number for a Steam game.
pub fn steam_game_url(appid: u32) -> String {
    format!("{API}/games/steam/{appid}")
}

/// One page of a game's covers, the first being 0: upright still images the host can convert,
/// without the ones tagged NSFW, humor or epilepsy.
pub fn covers_url(game: u64, page: u32) -> String {
    format!(
        "{API}/grids/game/{game}?dimensions=600x900,660x930,342x482&mimes=image/png,image/jpeg&types=static&nsfw=false&humor=false&epilepsy=false&limit={PAGE}&page={page}"
    )
}

/// The calendar year of a Unix time.
fn year(seconds: i64) -> i64 {
    // Days from the civil date (Howard Hinnant's algorithm).
    let days = seconds.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let march = day - (365 * year + year / 4 - year / 100);
    // The algorithm's year begins in March.
    year + era * 400 + i64::from(march >= 306)
}

fn game(value: &Value) -> Option<Game> {
    Some(Game {
        id: value.get("id")?.as_u64()?,
        name: value.get("name")?.as_str()?.to_owned(),
        year: value
            .get("release_date")
            .and_then(Value::as_i64)
            .filter(|seconds| *seconds > 0)
            .map(year),
    })
}

/// The games of a search answer, the most fitting first, as SteamGridDB has them.
pub fn games(body: &[u8]) -> Vec<Game> {
    let found = data(body).unwrap_or_default();
    found.iter().filter_map(game).take(GAMES).collect()
}

/// The game in the answer to [`steam_game_url`].
pub fn steam_game(body: &[u8]) -> Option<Game> {
    let answer: Value = serde_json::from_slice(body).ok()?;
    (answer.get("success")?.as_bool() == Some(true)).then(|| game(answer.get("data")?))?
}

/// The covers of an answer to [`covers_url`] and whether there is another page. Only images on
/// SteamGridDB's own servers, the small copy too.
pub fn covers(body: &[u8]) -> (Vec<Cover>, bool) {
    let list = data(body).unwrap_or_default();
    let covers = list
        .iter()
        .filter_map(|cover| {
            let image = |field: &str| {
                let url = cover.get(field)?.as_str()?;
                steamgriddb_image(url).then(|| url.to_owned())
            };
            Some(Cover {
                id: cover.get("id")?.as_u64()?,
                url: image("url")?,
                thumb: image("thumb")?,
                author: cover
                    .pointer("/author/name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned),
            })
        })
        .collect();
    let more = || {
        let answer: Value = serde_json::from_slice(body).ok()?;
        let number = |field: &str| answer.get(field)?.as_u64();
        Some((number("page")? + 1) * number("limit")? < number("total")?)
    };
    (covers, more().unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_games_of_one_name_are_told_apart_by_their_year() {
        // As SteamGridDB answered on 23 December 2026.
        let body = br#"{"success":true,"data":[
            {"id":8887,"name":"Prey","verified":true,"types":["steam"],"release_date":1152514800},
            {"id":12133,"name":"Prey","verified":true,"types":["steam"],"release_date":1493992800},
            {"id":5277091,"name":"Prey 2","verified":true,"types":[]}
        ]}"#;
        let found = games(body);
        let shown: Vec<_> = found.iter().map(|game| (game.id, game.year)).collect();
        assert_eq!(
            shown,
            [(8887, Some(2006)), (12133, Some(2017)), (5277091, None)]
        );
        assert!(games(br#"{"success":false,"errors":["No"]}"#).is_empty());
        assert!(games(b"<html>").is_empty());
    }

    #[test]
    fn a_name_that_finds_hundreds_shows_a_handful() {
        let many: Vec<_> = (0..40)
            .map(|id| serde_json::json!({"id": id, "name": format!("Desktop {id}")}))
            .collect();
        let body = serde_json::json!({"success": true, "data": many}).to_string();
        assert_eq!(games(body.as_bytes()).len(), GAMES);
    }

    #[test]
    fn a_steam_game_is_one_game() {
        let body = br#"{"success":true,"data":{"id":5277816,"name":"Elden Ring","release_date":1642723200,"types":["steam"],"verified":true}}"#;
        let found = steam_game(body).unwrap();
        assert_eq!((found.id, found.year), (5277816, Some(2022)));
        assert_eq!(steam_game(br#"{"success":false,"errors":["No"]}"#), None);
        assert_eq!(
            steam_game_url(1245620),
            "https://www.steamgriddb.com/api/v2/games/steam/1245620"
        );
    }

    #[test]
    fn a_page_holds_only_steamgriddbs_images_and_says_whether_more_follow() {
        let page = |page: u32, total: u32| {
            serde_json::json!({"success": true, "page": page, "total": total, "limit": 50, "data": [
                {"id": 1, "url": "https://cdn2.steamgriddb.com/grid/a.png", "thumb": "https://cdn2.steamgriddb.com/thumb/a.jpg", "author": {"name": "excalibur"}},
                {"id": 2, "url": "https://evil.example/grid/b.png", "thumb": "https://cdn2.steamgriddb.com/thumb/b.jpg"},
                {"id": 3, "url": "https://cdn2.steamgriddb.com/grid/c.png", "thumb": "https://cdn2.steamgriddb.com@evil.example/c.jpg"},
                {"id": 4, "url": "https://cdn2.steamgriddb.com/grid/d.jpg", "thumb": "https://cdn2.steamgriddb.com/thumb/d.jpg", "author": {"name": " "}},
            ]})
            .to_string()
        };
        let (found, more) = covers(page(0, 607).as_bytes());
        assert!(more);
        assert_eq!(
            found.iter().map(|cover| cover.id).collect::<Vec<_>>(),
            [1, 4]
        );
        assert_eq!(found[0].author.as_deref(), Some("excalibur"));
        assert_eq!(found[1].author, None);
        assert!(covers(page(11, 607).as_bytes()).1, "seven are left");
        assert!(!covers(page(12, 607).as_bytes()).1, "the last page");
        assert!(!covers(page(0, 50).as_bytes()).1, "one full page");
        assert_eq!(covers(b"not json"), (Vec::new(), false));
        let url = covers_url(5277816, 3);
        assert!(url.ends_with("&limit=50&page=3"), "{url}");
        assert!(url.contains("nsfw=false&humor=false&epilepsy=false"));
    }

    #[test]
    fn years_change_at_new_year() {
        for (seconds, expected) in [
            (0, 1970),
            (946_684_799, 1999),
            (946_684_800, 2000),
            (951_782_400, 2000),
            (1_798_761_599, 2026),
            (1_798_761_600, 2027),
        ] {
            assert_eq!(year(seconds), expected, "{seconds}");
        }
    }
}
