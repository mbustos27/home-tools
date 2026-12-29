//! Live game scouting and summoner lookup, through the running client.
//! No API key. Players the game hides stay hidden: scouting starts only
//! once the game itself has named everyone (loading screen onward), never
//! in champion select.

use crate::lcu::Lcu;
use crate::state::get_json;
use crate::statics::Statics;
use serde_json::{json, Value};

pub const SCOUT_PHASES: [&str; 3] = ["GameStart", "InProgress", "Reconnect"];
const HISTORY: usize = 20;
const MAX_TRIES: u8 = 3;
const CURRENT_SUMMONER: &str = "/lol-summoner/v1/current-summoner";
/// The local player's mastery of every champion they have played: a list
/// of objects with `championId`, `championLevel` and `championPoints`.
const MASTERY: &str = "/lol-champion-mastery/v1/local-player/champion-mastery";

pub struct Player {
    puuid: String,
    champion: i64,
    enemy: bool,
    you: bool,
    detail: Option<Value>,
    /// Lookups made so far; a player is given up on after [`MAX_TRIES`].
    tries: u8,
}

pub struct Scout {
    game_id: i64,
    players: Vec<Player>,
}

/// A PUUID goes into a request path, so only plain characters are allowed.
fn valid_puuid(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

pub fn encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn title(word: &str) -> String {
    let lower = word.to_ascii_lowercase();
    let mut chars = lower.chars();
    chars.next().map(|c| c.to_ascii_uppercase().to_string() + chars.as_str()).unwrap_or_default()
}

/// "Gold II · 45 LP", "Master · 120 LP", or "Unranked".
pub fn rank_text(entry: &Value) -> String {
    let tier = entry["tier"].as_str().unwrap_or("");
    if tier.is_empty() || tier.eq_ignore_ascii_case("NONE") {
        return "Unranked".to_string();
    }
    let division = entry["division"].as_str().unwrap_or("");
    let lp = entry["leaguePoints"].as_i64().unwrap_or(0);
    if division.is_empty() || division.eq_ignore_ascii_case("NA") {
        format!("{} · {lp} LP", title(tier))
    } else {
        format!("{} {division} · {lp} LP", title(tier))
    }
}

/// A short name for a queue. Known ids first, then the game mode the
/// client reports, so a new queue never shows as a bare number.
pub fn queue_name(id: i64, mode: &str) -> String {
    match id {
        400 => "Draft".to_string(),
        420 => "Ranked Solo".to_string(),
        430 => "Blind".to_string(),
        440 => "Ranked Flex".to_string(),
        450 => "ARAM".to_string(),
        480 | 490 => "Quickplay".to_string(),
        700 => "Clash".to_string(),
        900 | 1900 => "URF".to_string(),
        1700 | 1710 | 1750 => "Arena".to_string(),
        2400 => "ARAM: Mayhem".to_string(),
        other => match mode {
            "CLASSIC" => "Summoner's Rift".to_string(),
            "ARAM" => "ARAM".to_string(),
            "KIWI" => "ARAM: Mayhem".to_string(),
            "CHERRY" => "Arena".to_string(),
            "URF" | "ARURF" => "URF".to_string(),
            "" => format!("Queue {other}"),
            mode => title(mode),
        },
    }
}

fn record(wins: i64, losses: i64) -> Value {
    json!({"wins": wins, "losses": losses})
}

/// The local player's PUUID: one request. None when nobody is signed in.
pub fn own_puuid(lcu: &dyn Lcu) -> Option<String> {
    get_json(lcu, CURRENT_SUMMONER).and_then(|s| s["puuid"].as_str().map(str::to_string))
}

/// What one champion adds up to within the listed games.
#[derive(Default)]
struct ChampionTally {
    champion: i64,
    games: i64,
    wins: i64,
    kills: i64,
    deaths: i64,
    assists: i64,
}

/// How many champions the lookup lists.
const TOP_CHAMPIONS: usize = 8;

/// The champions of the counted games, most played first; equal counts keep
/// the more recently played one first. KDA is (kills + assists) / deaths
/// over all of a champion's games, a deathless record counting as one death.
fn top_champions(tallies: &mut [ChampionTally], champion_name: &dyn Fn(i64) -> String) -> Value {
    tallies.sort_by_key(|t| std::cmp::Reverse(t.games));
    let line = |t: &ChampionTally| {
        let kda = (t.kills + t.assists) as f64 / t.deaths.max(1) as f64;
        json!({"champion_id": t.champion, "champion": champion_name(t.champion), "games": t.games, "wins": t.wins, "losses": t.games - t.wins, "kda": (kda * 10.0).round() / 10.0})
    };
    json!(tallies.iter().take(TOP_CHAMPIONS).map(line).collect::<Vec<_>>())
}

const NO_MATCH: &str = "That match is not available.";
const NO_CLIENT: &str = "The League client did not answer.";

/// One finished game with both teams, as the client keeps it: one request to
/// `/lol-match-history/v1/games/{gameId}`. Team 0 is the blue side (team id
/// 100), team 1 the red side (200); players are listed richest first. Only
/// the viewer's row carries `you`. What the client does not say is left out.
pub fn match_detail(lcu: &dyn Lcu, statics: &Statics, game_id: u64, viewer_puuid: Option<&str>) -> Result<Value, String> {
    let (status, body) = lcu.get(&format!("/lol-match-history/v1/games/{game_id}")).map_err(|_| NO_CLIENT.to_string())?;
    if status != 200 {
        return Err(NO_MATCH.to_string());
    }
    let game: Value = serde_json::from_str(&body).map_err(|_| NO_MATCH.to_string())?;
    let participants = game["participants"].as_array().ok_or(NO_MATCH)?;
    let no_identities = Vec::new();
    let identities = game["participantIdentities"].as_array().unwrap_or(&no_identities);
    let viewer = viewer_puuid.filter(|v| !v.is_empty());
    let text = |v: &Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);

    let mut teams = Vec::new();
    let mut seen = 0;
    for (team, team_id) in [100, 200].into_iter().enumerate() {
        let mut won = None;
        // Gold beside each row, to sort by; a player without it counts as 0.
        let mut rows: Vec<(i64, Value)> = Vec::new();
        for p in participants.iter().filter(|p| p["teamId"].as_i64() == Some(team_id)) {
            let stats = &p["stats"];
            let mut row = json!({});
            let player = p["participantId"].as_i64().and_then(|id| identities.iter().find(|i| i["participantId"].as_i64() == Some(id))).map(|i| &i["player"]);
            if let Some(player) = player {
                // Older records carry only the one-part summoner name.
                let name = match (text(&player["gameName"]), text(&player["tagLine"])) {
                    (Some(name), Some(tag)) => Some(format!("{name}#{tag}")),
                    (Some(name), None) => Some(name),
                    (None, _) => text(&player["summonerName"]),
                };
                if let Some(name) = name {
                    row["name"] = json!(name);
                }
                if viewer.is_some() && player["puuid"].as_str() == viewer {
                    row["you"] = json!(true);
                }
            }
            if let Some(id) = p["championId"].as_i64().filter(|id| *id > 0) {
                row["champion_id"] = json!(id);
                if let Some(name) = statics.champion_known(id) {
                    row["champion"] = json!(name);
                }
            }
            for (key, field) in [("kills", "kills"), ("deaths", "deaths"), ("assists", "assists"), ("gold", "goldEarned")] {
                if let Some(n) = stats[field].as_i64() {
                    row[key] = json!(n);
                }
            }
            let (lane, jungle) = (stats["totalMinionsKilled"].as_i64(), stats["neutralMinionsKilled"].as_i64());
            if lane.is_some() || jungle.is_some() {
                row["cs"] = json!(lane.unwrap_or(0) + jungle.unwrap_or(0));
            }
            won = won.or(stats["win"].as_bool());
            rows.push((stats["goldEarned"].as_i64().unwrap_or(0), row));
        }
        // The team's own line says "Win" or "Fail" when no player row does.
        let won = won.or_else(|| {
            let line = game["teams"].as_array()?.iter().find(|t| t["teamId"].as_i64() == Some(team_id))?;
            match line["win"].as_str()? {
                "Win" => Some(true),
                "Fail" => Some(false),
                _ => None,
            }
        });
        seen += rows.len();
        rows.sort_by_key(|(gold, _)| std::cmp::Reverse(*gold));
        let mut entry = json!({"team": team});
        if let Some(won) = won {
            entry["won"] = json!(won);
        }
        entry["players"] = json!(rows.into_iter().map(|(_, row)| row).collect::<Vec<_>>());
        teams.push(entry);
    }
    if seen == 0 {
        return Err(NO_MATCH.to_string());
    }

    let mut out = json!({"match_id": game_id});
    if let Some(seconds) = game["gameDuration"].as_i64().filter(|s| *s >= 0) {
        out["minutes"] = json!(seconds / 60);
    }
    // The client counts in milliseconds; the page gets seconds.
    if let Some(created) = game["gameCreation"].as_i64().filter(|ms| *ms > 0) {
        out["when"] = json!(created / 1000);
    }
    let (queue, mode) = (game["queueId"].as_i64(), game["gameMode"].as_str());
    if queue.is_some() || mode.is_some() {
        out["mode"] = json!(queue_name(queue.unwrap_or(0), mode.unwrap_or("")));
    }
    out["teams"] = json!(teams);
    Ok(out)
}

/// A player's last games as the client lists them, newest first whatever
/// order they come in, at most [`HISTORY`].
fn recent_games(lcu: &dyn Lcu, puuid: &str) -> Option<Vec<Value>> {
    let path = format!("/lol-match-history/v1/products/lol/{puuid}/matches?begIndex=0&endIndex={}", HISTORY - 1);
    let Value::Array(mut games) = get_json(lcu, &path)?["games"]["games"].take() else { return None };
    games.sort_by_key(|g| std::cmp::Reverse(g["gameCreation"].as_i64().unwrap_or(0)));
    games.truncate(HISTORY);
    Some(games)
}

/// The champion the player was on and whether they won. None for a game
/// with no real result: custom and practice games, and unfinished ones.
fn outcome(game: &Value) -> Option<(i64, bool)> {
    if game["gameType"].as_str() == Some("CUSTOM_GAME") {
        return None;
    }
    let me = &game["participants"][0];
    Some((me["championId"].as_i64().unwrap_or(0), me["stats"]["win"].as_bool()?))
}

/// The local player's own last games and champion mastery, kept small:
/// read once, then asked about any champion without another request.
#[derive(Debug, PartialEq)]
pub struct Mine {
    /// Champion and result of each counted game.
    games: Vec<(i64, bool)>,
    /// Champion, level and points. Empty when the client did not say.
    mastery: Vec<(i64, i64, i64)>,
}

/// Reads the local player's last games and mastery: three requests. None
/// when the player or the games cannot be read; mastery alone may be missing.
pub fn mine(lcu: &dyn Lcu) -> Option<Mine> {
    let puuid = own_puuid(lcu).filter(|p| valid_puuid(p))?;
    let games = recent_games(lcu, &puuid)?.iter().filter_map(outcome).collect();
    let entry = |m: &Value| Some((m["championId"].as_i64()?, m["championLevel"].as_i64()?, m["championPoints"].as_i64()?));
    let mastery = get_json(lcu, MASTERY).and_then(|list| Some(list.as_array()?.iter().filter_map(entry).collect()));
    Some(Mine { games, mastery: mastery.unwrap_or_default() })
}

impl Mine {
    /// The player's record on one champion within their last games, with
    /// the mastery level and points when the client has them.
    pub fn on(&self, champion: i64) -> Value {
        let on_it = || self.games.iter().filter(|(id, _)| *id == champion);
        let (games, wins) = (on_it().count(), on_it().filter(|(_, win)| *win).count());
        let mut out = json!({"games": games, "wins": wins, "losses": games - wins});
        if let Some((_, level, points)) = self.mastery.iter().find(|(id, _, _)| *id == champion) {
            out["mastery_level"] = json!(level);
            out["mastery_points"] = json!(points);
        }
        out
    }
}

/// Name, level, solo queue rank, last games. `champion` adds that champion's
/// record within those games. Anything the client does not return is left out.
pub fn profile(lcu: &dyn Lcu, puuid: &str, champion: Option<i64>, champion_name: &dyn Fn(i64) -> String) -> Value {
    if !valid_puuid(puuid) {
        return json!({"name": "Hidden or bot"});
    }
    let mut out = json!({});
    if let Some(s) = get_json(lcu, &format!("/lol-summoner/v2/summoners/puuid/{puuid}")) {
        let name = s["gameName"].as_str().unwrap_or("");
        let tag = s["tagLine"].as_str().unwrap_or("");
        out["name"] = json!(if tag.is_empty() { name.to_string() } else { format!("{name}#{tag}") });
        out["level"] = json!(s["summonerLevel"].as_i64().unwrap_or(0));
    }
    if let Some(r) = get_json(lcu, &format!("/lol-ranked/v1/ranked-stats/{puuid}")) {
        let solo = &r["queueMap"]["RANKED_SOLO_5x5"];
        out["rank"] = json!(rank_text(solo));
        // For the rank crest: a known tier in lowercase, "" when unranked.
        out["tier"] = json!(crate::images::tier(solo["tier"].as_str().unwrap_or("")));
        let (w, l) = (solo["wins"].as_i64().unwrap_or(0), solo["losses"].as_i64().unwrap_or(0));
        if w + l > 0 {
            out["ranked"] = record(w, l);
        }
    }
    if let Some(games) = recent_games(lcu, puuid) {
        let (mut w, mut l, mut cw, mut cl) = (0, 0, 0, 0);
        let mut matches = Vec::new();
        let mut tallies: Vec<ChampionTally> = Vec::new();
        for game in &games {
            // Custom and practice games have no real result: leave them out.
            let Some((champ, win)) = outcome(game) else { continue };
            let stats = &game["participants"][0]["stats"];
            if win { w += 1 } else { l += 1 }
            if Some(champ) == champion {
                if win { cw += 1 } else { cl += 1 }
            }
            let at = tallies.iter().position(|t| t.champion == champ).unwrap_or_else(|| {
                tallies.push(ChampionTally { champion: champ, ..Default::default() });
                tallies.len() - 1
            });
            let tally = &mut tallies[at];
            tally.games += 1;
            tally.wins += i64::from(win);
            tally.kills += stats["kills"].as_i64().unwrap_or(0);
            tally.deaths += stats["deaths"].as_i64().unwrap_or(0);
            tally.assists += stats["assists"].as_i64().unwrap_or(0);
            let mut line = json!({
                "champion": champion_name(champ),
                "champion_id": champ,
                "win": win,
                "kda": format!("{}/{}/{}", stats["kills"].as_i64().unwrap_or(0), stats["deaths"].as_i64().unwrap_or(0), stats["assists"].as_i64().unwrap_or(0)),
                "queue": queue_name(game["queueId"].as_i64().unwrap_or(0), game["gameMode"].as_str().unwrap_or("")),
                "when": game["gameCreation"].as_i64().unwrap_or(0),
                "minutes": game["gameDuration"].as_i64().unwrap_or(0) / 60,
            });
            // The id that `match_detail` takes.
            if let Some(id) = game["gameId"].as_u64().filter(|id| *id > 0) {
                line["match_id"] = json!(id);
            }
            matches.push(line);
        }
        out["champions"] = top_champions(&mut tallies, champion_name);
        out["recent"] = record(w, l);
        if champion.is_some() {
            out["on_champion"] = record(cw, cl);
        }
        out["matches"] = json!(matches);
    }
    out
}

/// Who is in the current game, from the client's own game session.
fn roster(lcu: &dyn Lcu) -> Option<Scout> {
    let session = get_json(lcu, "/lol-gameflow/v1/session")?;
    if !SCOUT_PHASES.contains(&session["phase"].as_str()?) {
        return None;
    }
    let data = &session["gameData"];
    // Teamfight Tactics is another game: League ranks say nothing there.
    if data["queue"]["gameMode"].as_str() == Some("TFT") || session["map"]["gameMode"].as_str() == Some("TFT") {
        return None;
    }
    let me = own_puuid(lcu).unwrap_or_default();
    let teams: Vec<&Vec<Value>> = ["teamOne", "teamTwo"].iter().filter_map(|k| data[*k].as_array()).collect();
    let mine = teams.iter().position(|t| t.iter().any(|p| !me.is_empty() && p["puuid"].as_str() == Some(me.as_str()))).unwrap_or(0);
    let mut players = Vec::new();
    for (i, team) in teams.iter().enumerate() {
        for p in team.iter() {
            let puuid = p["puuid"].as_str().unwrap_or("").to_string();
            players.push(Player { you: !me.is_empty() && puuid == me, puuid, champion: p["championId"].as_i64().unwrap_or(0), enemy: i != mine, detail: None, tries: 0 });
        }
    }
    if players.is_empty() {
        return None;
    }
    Some(Scout { game_id: data["gameId"].as_i64().unwrap_or(0), players })
}

/// One step of scouting: keeps what is already known for this game and
/// looks up at most `budget` more players, so each page update stays quick.
pub fn step(lcu: &dyn Lcu, cache: &mut Option<Scout>, budget: usize, champion_name: &dyn Fn(i64) -> String) -> Value {
    let Some(fresh) = roster(lcu) else {
        *cache = None;
        return json!({"active": false});
    };
    let same = cache.as_ref().is_some_and(|c| {
        c.game_id == fresh.game_id && c.players.len() == fresh.players.len() && c.players.iter().zip(&fresh.players).all(|(a, b)| a.puuid == b.puuid && a.champion == b.champion)
    });
    if !same {
        *cache = Some(fresh);
    }
    let scout = cache.as_mut().expect("set above");
    // Players not tried yet go first, so one that keeps failing holds nobody up.
    let mut waiting: Vec<&mut Player> = scout.players.iter_mut().filter(|p| p.detail.is_none()).collect();
    waiting.sort_by_key(|p| p.tries);
    for player in waiting.into_iter().take(budget) {
        let mut detail = profile(lcu, &player.puuid, Some(player.champion), champion_name);
        if let Some(map) = detail.as_object_mut() {
            map.remove("matches");
            map.remove("champions");
        }
        player.tries += 1;
        // Without a name the lookup failed or timed out: try again in a later
        // step, and after the last try keep whatever came back.
        if detail.get("name").is_some() || player.tries >= MAX_TRIES {
            player.detail = Some(detail);
        }
    }
    let side = |enemy: bool| -> Vec<Value> {
        scout
            .players
            .iter()
            .filter(|p| p.enemy == enemy)
            .map(|p| {
                let mut row = p.detail.clone().unwrap_or_else(|| json!({"loading": true}));
                row["champion"] = json!(champion_name(p.champion));
                row["champion_id"] = json!(p.champion);
                row["you"] = json!(p.you);
                row
            })
            .collect()
    };
    json!({
        "active": true,
        "loading": scout.players.iter().filter(|p| p.detail.is_none()).count(),
        "mine": side(false),
        "enemy": side(true),
    })
}

/// Looks up a player by Riot ID ("Name#TAG"). Empty means yourself.
pub fn lookup(lcu: &dyn Lcu, riot_id: &str, champion_name: &dyn Fn(i64) -> String) -> Result<Value, String> {
    let riot_id = riot_id.trim();
    let puuid = if riot_id.is_empty() {
        own_puuid(lcu)
    } else {
        let (name, tag) = riot_id.rsplit_once('#').ok_or("Type the Riot ID as Name#TAG.")?;
        let (name, tag) = (name.trim(), tag.trim());
        if name.is_empty() || tag.is_empty() || riot_id.len() > 60 {
            return Err("Type the Riot ID as Name#TAG.".to_string());
        }
        get_json(lcu, &format!("/lol-summoner/v1/alias/lookup?gameName={}&tagLine={}", encode(name), encode(tag)))
            .or_else(|| get_json(lcu, &format!("/lol-summoner/v1/summoners?name={}", encode(&format!("{name}#{tag}")))))
            .and_then(|s| s["puuid"].as_str().map(str::to_string))
    };
    let puuid = puuid.filter(|p| valid_puuid(p)).ok_or("No player with that Riot ID was found.")?;
    Ok(profile(lcu, &puuid, None, champion_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Fake {
        gets: HashMap<String, String>,
        calls: RefCell<Vec<String>>,
    }

    impl Lcu for Fake {
        fn get(&self, path: &str) -> Result<(u16, String), String> {
            self.calls.borrow_mut().push(path.to_string());
            Ok(self.gets.get(path).map(|b| (200, b.clone())).unwrap_or((404, "{}".to_string())))
        }
        fn post(&self, _: &str, _: &str) -> Result<(u16, String), String> {
            panic!("scouting never writes")
        }
        fn put(&self, _: &str, _: &str) -> Result<(u16, String), String> {
            panic!("scouting never writes")
        }
        fn patch(&self, _: &str, _: &str) -> Result<(u16, String), String> {
            panic!("scouting never writes")
        }
    }

    fn names(id: i64) -> String {
        match id {
            266 => "Aatrox".to_string(),
            1 => "Annie".to_string(),
            other => format!("#{other}"),
        }
    }

    fn add_player(fake: &mut Fake, puuid: &str, name: &str) {
        fake.gets.insert(format!("/lol-summoner/v2/summoners/puuid/{puuid}"), format!(r#"{{"gameName":"{name}","tagLine":"NA1","summonerLevel":30}}"#));
        fake.gets.insert(
            format!("/lol-ranked/v1/ranked-stats/{puuid}"),
            r#"{"queueMap":{"RANKED_SOLO_5x5":{"tier":"GOLD","division":"II","leaguePoints":45,"wins":30,"losses":20}}}"#.to_string(),
        );
        fake.gets.insert(
            format!("/lol-match-history/v1/products/lol/{puuid}/matches?begIndex=0&endIndex=19"),
            r#"{"games":{"games":[
                {"queueId":420,"gameCreation":1700000000000,"gameDuration":1800,"participants":[{"championId":266,"stats":{"win":true,"kills":5,"deaths":2,"assists":7}}]},
                {"queueId":450,"gameCreation":1700000001000,"gameDuration":900,"participants":[{"championId":1,"stats":{"win":false,"kills":1,"deaths":9,"assists":3}}]},
                {"queueId":420,"participants":[{"championId":266,"stats":{"win":false}}]},
                {"queueId":420,"participants":[]}]}}"#
                .to_string(),
        );
    }

    fn in_game(phase: &str) -> Fake {
        let mut fake = Fake::default();
        fake.gets.insert("/lol-summoner/v1/current-summoner".to_string(), r#"{"puuid":"me-1","gameName":"Me","tagLine":"NA1"}"#.to_string());
        fake.gets.insert(
            "/lol-gameflow/v1/session".to_string(),
            format!(r#"{{"phase":"{phase}","gameData":{{"gameId":77,"teamOne":[{{"puuid":"foe-1","championId":1}},{{"puuid":"","championId":1}}],"teamTwo":[{{"puuid":"me-1","championId":266}},{{"puuid":"ally-1","championId":1}}]}}}}"#),
        );
        for (p, n) in [("me-1", "Me"), ("ally-1", "Ally"), ("foe-1", "Foe")] {
            add_player(&mut fake, p, n);
        }
        fake
    }

    #[test]
    fn rank_text_formats() {
        assert_eq!(rank_text(&json!({"tier":"GOLD","division":"II","leaguePoints":45})), "Gold II · 45 LP");
        assert_eq!(rank_text(&json!({"tier":"MASTER","division":"NA","leaguePoints":120})), "Master · 120 LP");
        assert_eq!(rank_text(&json!({"tier":"","division":"NA"})), "Unranked");
        assert_eq!(rank_text(&json!({"tier":"NONE"})), "Unranked");
        assert_eq!(rank_text(&json!(null)), "Unranked");
    }

    #[test]
    fn tier_is_lowercase_and_empty_when_unranked_or_unknown() {
        let tier_for = |solo: Value| {
            let mut fake = Fake::default();
            fake.gets.insert("/lol-ranked/v1/ranked-stats/p-1".to_string(), json!({"queueMap": {"RANKED_SOLO_5x5": solo}}).to_string());
            profile(&fake, "p-1", None, &names)["tier"].clone()
        };
        assert_eq!(tier_for(json!({"tier": "MASTER", "division": "NA", "leaguePoints": 120})), "master");
        assert_eq!(tier_for(json!({"tier": "Emerald", "division": "IV"})), "emerald");
        for unranked in [json!({"tier": "", "division": "NA"}), json!({"tier": "NONE"}), json!({}), json!({"tier": "../x"}), json!({"tier": 5})] {
            assert_eq!(tier_for(unranked), "");
        }
        // No answer about the rank at all: no rank and no tier.
        assert!(profile(&Fake::default(), "p-1", None, &names).get("tier").is_none());
    }

    #[test]
    fn encode_escapes_everything_unsafe() {
        assert_eq!(encode("A b#c/é"), "A%20b%23c%2F%C3%A9");
        assert_eq!(queue_name(420, "CLASSIC"), "Ranked Solo");
        assert_eq!(queue_name(9, ""), "Queue 9");
        assert_eq!(queue_name(2400, "KIWI"), "ARAM: Mayhem");
        assert_eq!(queue_name(1750, "CHERRY"), "Arena");
        assert_eq!(queue_name(9999, "KIWI"), "ARAM: Mayhem");
        assert_eq!(queue_name(9999, "ODYSSEY"), "Odyssey");
    }

    #[test]
    fn profile_counts_games_and_champion_games() {
        let fake = in_game("InProgress");
        let p = profile(&fake, "me-1", Some(266), &names);
        assert_eq!(p["name"], "Me#NA1");
        assert_eq!(p["rank"], "Gold II · 45 LP");
        assert_eq!(p["tier"], "gold");
        assert_eq!(p["ranked"], json!({"wins":30,"losses":20}));
        assert_eq!(p["recent"], json!({"wins":1,"losses":2}));
        assert_eq!(p["on_champion"], json!({"wins":1,"losses":1}));
        assert_eq!(p["matches"].as_array().unwrap().len(), 3);
        // Newest first: the list above is not in time order.
        assert_eq!(p["matches"][0], json!({"champion":"Annie","champion_id":1,"win":false,"kda":"1/9/3","queue":"ARAM","when":1700000001000i64,"minutes":15}));
        assert_eq!(p["matches"][1], json!({"champion":"Aatrox","champion_id":266,"win":true,"kda":"5/2/7","queue":"Ranked Solo","when":1700000000000i64,"minutes":30}));
    }

    #[test]
    fn profile_takes_the_newest_twenty_games_whatever_their_order() {
        let mut fake = Fake::default();
        // 25 games, oldest first; only the 5 oldest are wins.
        let games: Vec<Value> = (0..25).map(|i| json!({"queueId":420,"gameCreation":1_700_000_000_000i64 + i,"gameDuration":600,"participants":[{"championId":1,"stats":{"win": i < 5}}]})).collect();
        fake.gets.insert("/lol-match-history/v1/products/lol/p-1/matches?begIndex=0&endIndex=19".to_string(), json!({"games":{"games":games}}).to_string());
        let p = profile(&fake, "p-1", None, &names);
        assert_eq!(p["recent"], json!({"wins":0,"losses":20}));
        assert_eq!(p["matches"][0]["when"], 1_700_000_000_024i64);
        assert_eq!(p["matches"][19]["when"], 1_700_000_000_005i64);
    }

    #[test]
    fn teamfight_tactics_games_are_not_scouted() {
        for tft in [r#""gameData":{"queue":{"gameMode":"TFT"},"#, r#""map":{"gameMode":"TFT"},"gameData":{"#] {
            let mut fake = in_game("InProgress");
            let session = fake.gets["/lol-gameflow/v1/session"].replace(r#""gameData":{"#, tft);
            assert!(session.contains("TFT"));
            fake.gets.insert("/lol-gameflow/v1/session".to_string(), session);
            let mut cache = None;
            assert_eq!(step(&fake, &mut cache, 10, &names), json!({"active": false}), "{tft}");
            assert!(cache.is_none());
            assert!(!fake.calls.borrow().iter().any(|c| c.contains("ranked-stats") || c.contains("match-history")), "{tft}");
        }
        // Any other mode is still scouted.
        let mut fake = in_game("InProgress");
        let session = fake.gets["/lol-gameflow/v1/session"].replace(r#""gameData":{"#, r#""map":{"gameMode":"CLASSIC"},"gameData":{"queue":{"gameMode":"CLASSIC"},"#);
        fake.gets.insert("/lol-gameflow/v1/session".to_string(), session);
        assert_eq!(step(&fake, &mut None, 10, &names)["active"], true);
    }

    #[test]
    fn a_failed_lookup_is_tried_again_later_and_not_kept_as_empty() {
        let mut fake = in_game("InProgress");
        let summoner = "/lol-summoner/v2/summoners/puuid/foe-1".to_string();
        let answer = fake.gets.remove(&summoner).unwrap();
        let mut cache = None;
        let first = step(&fake, &mut cache, 10, &names);
        // The player whose name did not come back is still loading.
        assert_eq!(first["loading"], 1);
        assert_eq!(first["enemy"][0]["loading"], true);
        assert_eq!(first["enemy"][1]["name"], "Hidden or bot");
        assert_eq!(first["mine"][1]["name"], "Ally#NA1");
        // The client answers now: the next step fills the player in.
        fake.gets.insert(summoner.clone(), answer);
        let second = step(&fake, &mut cache, 10, &names);
        assert_eq!(second["loading"], 0);
        assert_eq!(second["enemy"][0]["name"], "Foe#NA1");
        assert_eq!(fake.calls.borrow().iter().filter(|c| **c == summoner).count(), 2);
    }

    #[test]
    fn a_player_who_never_answers_is_given_up_on_after_three_tries() {
        let mut fake = in_game("InProgress");
        let summoner = "/lol-summoner/v2/summoners/puuid/foe-1".to_string();
        fake.gets.remove(&summoner);
        let mut cache = None;
        assert_eq!(step(&fake, &mut cache, 10, &names)["loading"], 1);
        assert_eq!(step(&fake, &mut cache, 10, &names)["loading"], 1);
        let third = step(&fake, &mut cache, 10, &names);
        assert_eq!(third["loading"], 0);
        // What did come back is kept.
        assert!(third["enemy"][0].get("name").is_none());
        assert_eq!(third["enemy"][0]["rank"], "Gold II · 45 LP");
        step(&fake, &mut cache, 10, &names);
        assert_eq!(fake.calls.borrow().iter().filter(|c| **c == summoner).count(), 3);
    }

    #[test]
    fn a_failing_player_does_not_hold_up_the_others() {
        let mut fake = in_game("InProgress");
        fake.gets.remove("/lol-summoner/v2/summoners/puuid/foe-1");
        let mut cache = None;
        // One lookup per step; foe-1 is first in the list and fails.
        assert_eq!(step(&fake, &mut cache, 1, &names)["loading"], 4);
        let second = step(&fake, &mut cache, 1, &names);
        assert_eq!(second["loading"], 3);
        assert_eq!(second["enemy"][1]["name"], "Hidden or bot");
    }

    #[test]
    fn hidden_players_and_bad_puuids_are_never_looked_up() {
        let fake = in_game("InProgress");
        for bad in ["", "../lol-login/v1/session", "a b", "x?y=1"] {
            assert_eq!(profile(&fake, bad, None, &names), json!({"name": "Hidden or bot"}));
        }
        assert!(fake.calls.borrow().is_empty());
    }

    #[test]
    fn missing_answers_are_left_out() {
        let fake = Fake::default();
        assert_eq!(profile(&fake, "nobody-1", None, &names), json!({}));
    }

    #[test]
    fn no_scouting_in_champ_select_or_lobby() {
        for phase in ["ChampSelect", "Lobby", "None", "EndOfGame"] {
            let fake = in_game(phase);
            let mut cache = None;
            assert_eq!(step(&fake, &mut cache, 10, &names), json!({"active": false}), "{phase}");
            assert!(!fake.calls.borrow().iter().any(|c| c.contains("ranked-stats") || c.contains("match-history")), "{phase}");
        }
    }

    #[test]
    fn step_splits_teams_fills_in_steps_and_looks_each_player_up_once() {
        let fake = in_game("InProgress");
        let mut cache = None;
        let first = step(&fake, &mut cache, 2, &names);
        assert_eq!(first["active"], true);
        assert_eq!(first["loading"], 2);
        // My team is teamTwo here; I am marked.
        assert_eq!(first["mine"].as_array().unwrap().len(), 2);
        assert_eq!(first["mine"][0]["you"], true);
        assert_eq!(first["mine"][0]["champion"], "Aatrox");
        assert_eq!(first["enemy"][0]["name"], "Foe#NA1");
        assert_eq!(first["enemy"][1]["name"], "Hidden or bot");
        assert_eq!(first["mine"][0]["loading"], true);
        // Every row has the champion id, loading or not; the tier comes with the rank.
        assert_eq!(first["mine"][0], json!({"loading": true, "champion": "Aatrox", "champion_id": 266, "you": true}));
        assert_eq!((&first["enemy"][0]["champion_id"], &first["enemy"][0]["tier"]), (&json!(1), &json!("gold")));
        assert_eq!(first["enemy"][1], json!({"name": "Hidden or bot", "champion": "Annie", "champion_id": 1, "you": false}));
        let second = step(&fake, &mut cache, 2, &names);
        assert_eq!(second["loading"], 0);
        assert_eq!(second["mine"][0]["on_champion"], json!({"wins":1,"losses":1}));
        assert!(second["mine"][0].get("matches").is_none());
        step(&fake, &mut cache, 2, &names);
        let calls = fake.calls.borrow();
        assert_eq!(calls.iter().filter(|c| c.contains("ranked-stats")).count(), 3);
        assert_eq!(calls.iter().filter(|c| c.contains("match-history")).count(), 3);
    }

    #[test]
    fn a_new_game_starts_over_and_leaving_the_game_clears() {
        let mut fake = in_game("InProgress");
        let mut cache = None;
        step(&fake, &mut cache, 10, &names);
        let session = fake.gets["/lol-gameflow/v1/session"].replace("\"gameId\":77", "\"gameId\":78");
        fake.gets.insert("/lol-gameflow/v1/session".to_string(), session);
        assert_eq!(step(&fake, &mut cache, 0, &names)["loading"], 4);
        fake.gets.insert("/lol-gameflow/v1/session".to_string(), r#"{"phase":"EndOfGame"}"#.to_string());
        assert_eq!(step(&fake, &mut cache, 10, &names)["active"], false);
        assert!(cache.is_none());
    }

    #[test]
    fn lookup_by_riot_id_and_self() {
        let mut fake = in_game("None");
        fake.gets.insert("/lol-summoner/v1/alias/lookup?gameName=Some%20Foe&tagLine=NA1".to_string(), r#"{"puuid":"foe-1"}"#.to_string());
        assert_eq!(lookup(&fake, " Some Foe#NA1 ", &names).unwrap()["name"], "Foe#NA1");
        let me = lookup(&fake, "", &names).unwrap();
        assert_eq!((&me["name"], &me["tier"], &me["matches"][0]["champion_id"]), (&json!("Me#NA1"), &json!("gold"), &json!(1)));
        // Older clients: the second way of asking.
        fake.gets.insert("/lol-summoner/v1/summoners?name=Old%23EUW".to_string(), r#"{"puuid":"ally-1"}"#.to_string());
        assert_eq!(lookup(&fake, "Old#EUW", &names).unwrap()["name"], "Ally#NA1");
    }

    const HISTORY_PATH: &str = "/lol-match-history/v1/products/lol/me-1/matches?begIndex=0&endIndex=19";

    #[test]
    fn your_record_counts_the_champion_within_your_last_games() {
        let mut fake = in_game("ChampSelect");
        fake.gets.insert(
            HISTORY_PATH.to_string(),
            r#"{"games":{"games":[
                {"gameType":"MATCHED_GAME","gameCreation":5,"participants":[{"championId":266,"stats":{"win":true}}]},
                {"gameType":"MATCHED_GAME","gameCreation":4,"participants":[{"championId":266,"stats":{"win":false}}]},
                {"gameType":"CUSTOM_GAME","gameCreation":3,"participants":[{"championId":266,"stats":{"win":false}}]},
                {"gameType":"MATCHED_GAME","gameCreation":2,"participants":[{"championId":1,"stats":{"win":true}}]},
                {"gameType":"MATCHED_GAME","gameCreation":1,"participants":[{"championId":266,"stats":{"win":true}}]},
                {"gameType":"MATCHED_GAME","gameCreation":0,"participants":[{"championId":266,"stats":{}}]}]}}"#
                .to_string(),
        );
        fake.gets.insert(
            MASTERY.to_string(),
            r#"[{"championId":266,"championLevel":7,"championPoints":123456,"puuid":"me-1"},{"championId":1,"championLevel":2},{"championLevel":9,"championPoints":9}]"#.to_string(),
        );
        let mine = mine(&fake).unwrap();
        // The practice game and the one without a result are not counted.
        assert_eq!(mine.on(266), json!({"games": 3, "wins": 2, "losses": 1, "mastery_level": 7, "mastery_points": 123456}));
        // A mastery entry without points is not used; a champion never played has no games.
        assert_eq!(mine.on(1), json!({"games": 1, "wins": 1, "losses": 0}));
        assert_eq!(mine.on(103), json!({"games": 0, "wins": 0, "losses": 0}));
        // Three reads in all, however many champions are asked about.
        assert_eq!(*fake.calls.borrow(), vec![CURRENT_SUMMONER.to_string(), HISTORY_PATH.to_string(), MASTERY.to_string()]);
    }

    #[test]
    fn your_record_takes_the_newest_twenty_games() {
        let mut fake = in_game("ChampSelect");
        // 25 games, oldest first; only the 5 oldest are wins.
        let games: Vec<Value> = (0..25).map(|i| json!({"gameCreation": i, "participants": [{"championId": 266, "stats": {"win": i < 5}}]})).collect();
        fake.gets.insert(HISTORY_PATH.to_string(), json!({"games": {"games": games}}).to_string());
        assert_eq!(mine(&fake).unwrap().on(266), json!({"games": 20, "wins": 0, "losses": 20}));
    }

    #[test]
    fn your_record_leaves_mastery_out_when_it_cannot_be_read() {
        for mastery in [None, Some("not json"), Some(r#"{"message":"not ready"}"#), Some("[]"), Some(r#"[{"championId":"266","championLevel":7,"championPoints":1}]"#)] {
            let mut fake = in_game("ChampSelect");
            if let Some(text) = mastery {
                fake.gets.insert(MASTERY.to_string(), text.to_string());
            }
            // The sample list has one win and one loss on champion 266.
            assert_eq!(mine(&fake).unwrap().on(266), json!({"games": 2, "wins": 1, "losses": 1}), "{mastery:?}");
        }
    }

    #[test]
    fn there_is_no_record_without_the_player_or_the_games() {
        let mut fake = in_game("ChampSelect");
        fake.gets.remove(HISTORY_PATH);
        assert_eq!(mine(&fake), None);
        let mut fake = in_game("ChampSelect");
        fake.gets.insert(HISTORY_PATH.to_string(), r#"{"games":{}}"#.to_string());
        assert_eq!(mine(&fake), None);
        // No player, or a puuid that could not go into a path: nothing else is asked.
        for summoner in [None, Some(r#"{"gameName":"Me"}"#), Some(r#"{"puuid":"../x"}"#)] {
            let mut fake = in_game("ChampSelect");
            fake.gets.remove(CURRENT_SUMMONER);
            if let Some(text) = summoner {
                fake.gets.insert(CURRENT_SUMMONER.to_string(), text.to_string());
            }
            assert_eq!(mine(&fake), None, "{summoner:?}");
            assert_eq!(fake.calls.borrow().len(), 1, "{summoner:?}");
        }
    }

    fn statics() -> Statics {
        crate::statics::tests::sample()
    }

    /// A fake client that knows one game, 9001.
    fn with_game(game: Value) -> Fake {
        let mut fake = Fake::default();
        fake.gets.insert("/lol-match-history/v1/games/9001".to_string(), game.to_string());
        fake
    }

    fn player(id: i64, team: i64, champion: i64, gold: i64, win: bool) -> Value {
        json!({"participantId": id, "teamId": team, "championId": champion, "stats": {"win": win, "kills": id, "deaths": 2, "assists": 7, "goldEarned": gold, "totalMinionsKilled": 180, "neutralMinionsKilled": 21}})
    }

    fn identity(id: i64, name: &str, puuid: &str) -> Value {
        json!({"participantId": id, "player": {"gameName": name, "tagLine": "NA1", "puuid": puuid, "summonerName": ""}})
    }

    fn full_game() -> Value {
        json!({
            "gameId": 9001, "gameCreation": 1_700_000_000_123i64, "gameDuration": 1890, "queueId": 420, "gameMode": "CLASSIC", "gameType": "MATCHED_GAME",
            "teams": [{"teamId": 100, "win": "Fail"}, {"teamId": 200, "win": "Win"}],
            "participants": [player(1, 100, 266, 9000, false), player(2, 100, 1, 12345, false), player(3, 200, 1, 8000, true), player(4, 200, 266, 15000, true)],
            "participantIdentities": [identity(1, "Blue One", "p-1"), identity(2, "Blue Two", "p-2"), identity(3, "Red One", "p-3"), identity(4, "Red Two", "p-4")],
        })
    }

    #[test]
    fn match_detail_lists_both_teams_richest_first_and_marks_the_viewer() {
        let fake = with_game(full_game());
        let detail = match_detail(&fake, &statics(), 9001, Some("p-1")).unwrap();
        assert_eq!(
            detail,
            json!({
                "match_id": 9001, "minutes": 31, "when": 1_700_000_000, "mode": "Ranked Solo",
                "teams": [
                    {"team": 0, "won": false, "players": [
                        {"name": "Blue Two#NA1", "champion_id": 1, "kills": 2, "deaths": 2, "assists": 7, "gold": 12345, "cs": 201},
                        {"name": "Blue One#NA1", "champion_id": 266, "champion": "Aatrox", "kills": 1, "deaths": 2, "assists": 7, "gold": 9000, "cs": 201, "you": true},
                    ]},
                    {"team": 1, "won": true, "players": [
                        {"name": "Red Two#NA1", "champion_id": 266, "champion": "Aatrox", "kills": 4, "deaths": 2, "assists": 7, "gold": 15000, "cs": 201},
                        {"name": "Red One#NA1", "champion_id": 1, "kills": 3, "deaths": 2, "assists": 7, "gold": 8000, "cs": 201},
                    ]},
                ],
            })
        );
        // One read, of the match itself.
        assert_eq!(*fake.calls.borrow(), vec!["/lol-match-history/v1/games/9001".to_string()]);
        // Nobody is marked without a viewer, with an empty one, or with one who was not in the game.
        for viewer in [None, Some(""), Some("p-9")] {
            let detail = match_detail(&fake, &statics(), 9001, viewer).unwrap();
            assert!(!detail.to_string().contains("\"you\""), "{viewer:?}");
        }
    }

    #[test]
    fn match_detail_without_identities_has_no_names_and_marks_nobody() {
        for identities in [None, Some(json!([])), Some(json!("soon")), Some(json!([{"participantId": 1}, {"participantId": 2, "player": {"gameName": "", "tagLine": "NA1"}}, {"player": {"gameName": "Stray", "puuid": "p-1"}}]))] {
            let mut game = full_game();
            match &identities {
                Some(list) => game["participantIdentities"] = list.clone(),
                None => {
                    game.as_object_mut().unwrap().remove("participantIdentities");
                }
            }
            let detail = match_detail(&with_game(game), &statics(), 9001, Some("p-1")).unwrap();
            let text = detail.to_string();
            assert!(!text.contains("\"name\"") && !text.contains("\"you\""), "{identities:?}");
            assert_eq!(detail["teams"][0]["players"].as_array().unwrap().len(), 2);
            assert_eq!(detail["teams"][1]["players"][0]["gold"], 15000);
        }
    }

    #[test]
    fn match_detail_names_fall_back_to_what_the_record_has() {
        let mut game = full_game();
        game["participantIdentities"] = json!([
            {"participantId": 1, "player": {"gameName": "NoTag", "tagLine": ""}},
            {"participantId": 2, "player": {"gameName": "", "tagLine": "", "summonerName": "Old Name"}},
            {"participantId": 3, "player": {"gameName": " ", "summonerName": " "}},
        ]);
        let detail = match_detail(&with_game(game), &statics(), 9001, None).unwrap();
        assert_eq!(detail["teams"][0]["players"][0]["name"], "Old Name");
        assert_eq!(detail["teams"][0]["players"][1]["name"], "NoTag");
        assert!(detail["teams"][1]["players"][0].get("name").is_none());
        assert!(detail["teams"][1]["players"][1].get("name").is_none());
    }

    #[test]
    fn match_detail_of_a_remake_shows_the_short_game_as_it_is() {
        // Three minutes, nobody did anything, one team still "won".
        let quiet = |id: i64, team: i64, win: bool| json!({"participantId": id, "teamId": team, "championId": 266, "stats": {"win": win, "kills": 0, "deaths": 0, "assists": 0, "goldEarned": 500, "totalMinionsKilled": 0, "neutralMinionsKilled": 0, "gameEndedInEarlySurrender": true}});
        let game = json!({"gameCreation": 1_700_000_000_000i64, "gameDuration": 185, "queueId": 420, "gameMode": "CLASSIC", "participants": [quiet(1, 100, false), quiet(2, 200, true)]});
        let detail = match_detail(&with_game(game), &statics(), 9001, None).unwrap();
        assert_eq!((&detail["minutes"], &detail["teams"][0]["won"], &detail["teams"][1]["won"]), (&json!(3), &json!(false), &json!(true)));
        assert_eq!(detail["teams"][0]["players"][0], json!({"champion_id": 266, "champion": "Aatrox", "kills": 0, "deaths": 0, "assists": 0, "gold": 500, "cs": 0}));
        // Under a minute is 0 minutes, not left out.
        let game = json!({"gameDuration": 42, "participants": [quiet(1, 100, false)]});
        assert_eq!(match_detail(&with_game(game), &statics(), 9001, None).unwrap()["minutes"], 0);
    }

    #[test]
    fn match_detail_leaves_out_what_the_client_does_not_say() {
        let game = json!({"participants": [
            {"teamId": 100},
            {"teamId": 100, "championId": 0, "stats": {"kills": 3, "neutralMinionsKilled": 40}},
            {"teamId": 200, "championId": 99999, "stats": {"goldEarned": "lots", "win": "yes"}},
            {"teamId": 300, "championId": 266},
            {"championId": 266},
        ]});
        let detail = match_detail(&with_game(game), &statics(), 9001, Some("p-1")).unwrap();
        // No time, length, mode or result is made up; both teams are always there.
        assert_eq!(
            detail,
            json!({"match_id": 9001, "teams": [
                {"team": 0, "players": [{}, {"kills": 3, "cs": 40}]},
                {"team": 1, "players": [{"champion_id": 99999}]},
            ]})
        );
        // The mode comes from whichever of the two fields is there.
        let only = |extra: Value| {
            let mut game = json!({"participants": [{"teamId": 100}]});
            game.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            match_detail(&with_game(game), &statics(), 9001, None).unwrap()["mode"].clone()
        };
        assert_eq!(only(json!({"queueId": 450})), "ARAM");
        assert_eq!(only(json!({"gameMode": "KIWI"})), "ARAM: Mayhem");
        assert_eq!(only(json!({"queueId": 0, "gameMode": "CLASSIC"})), "Summoner's Rift");
    }

    #[test]
    fn match_detail_takes_the_result_from_the_team_line_when_players_have_none() {
        let mut game = full_game();
        for p in game["participants"].as_array_mut().unwrap() {
            p["stats"].as_object_mut().unwrap().remove("win");
        }
        let detail = match_detail(&with_game(game.clone()), &statics(), 9001, None).unwrap();
        assert_eq!((&detail["teams"][0]["won"], &detail["teams"][1]["won"]), (&json!(false), &json!(true)));
        // A word that is neither: no result.
        game["teams"] = json!([{"teamId": 100, "win": "Maybe"}, {"teamId": 200}]);
        let detail = match_detail(&with_game(game), &statics(), 9001, None).unwrap();
        assert!(detail["teams"][0].get("won").is_none() && detail["teams"][1].get("won").is_none());
    }

    #[test]
    fn a_match_the_client_does_not_know_is_a_plain_sentence() {
        // An unknown id, an answer that is not a game, and a game with nobody on either side.
        assert_eq!(match_detail(&Fake::default(), &statics(), 5, None).unwrap_err(), "That match is not available.");
        for body in [json!("not ready"), json!({"message": "x"}), json!({"participants": []}), json!({"participants": [{"teamId": 300}]})] {
            assert_eq!(match_detail(&with_game(body.clone()), &statics(), 9001, None).unwrap_err(), "That match is not available.", "{body}");
        }
        let mut fake = Fake::default();
        fake.gets.insert("/lol-match-history/v1/games/9001".to_string(), "<html>".to_string());
        assert_eq!(match_detail(&fake, &statics(), 9001, None).unwrap_err(), "That match is not available.");

        struct Down;
        impl Lcu for Down {
            fn get(&self, _: &str) -> Result<(u16, String), String> {
                Err("refused".to_string())
            }
            fn post(&self, _: &str, _: &str) -> Result<(u16, String), String> {
                panic!("never writes")
            }
            fn put(&self, _: &str, _: &str) -> Result<(u16, String), String> {
                panic!("never writes")
            }
            fn patch(&self, _: &str, _: &str) -> Result<(u16, String), String> {
                panic!("never writes")
            }
        }
        assert_eq!(match_detail(&Down, &statics(), 9001, None).unwrap_err(), "The League client did not answer.");
    }

    #[test]
    fn lookup_matches_carry_the_match_id_and_champions_are_summed() {
        let mut fake = in_game("None");
        let game = |id: Value, at: i64, champion: i64, win: bool, k: i64, d: i64, a: i64| json!({"gameId": id, "gameType": "MATCHED_GAME", "queueId": 420, "gameCreation": at, "gameDuration": 1800, "participants": [{"championId": champion, "stats": {"win": win, "kills": k, "deaths": d, "assists": a}}]});
        let mut games = vec![
            game(json!(101), 9, 1, true, 4, 0, 6),
            game(json!(102), 8, 266, true, 5, 2, 7),
            game(json!(103), 7, 266, false, 1, 3, 3),
            game(json!(104), 6, 266, true, 10, 0, 0),
            game(json!(0), 5, 77, false, 0, 4, 1),
            game(json!("x"), 4, 1, false, 0, 0, 0),
        ];
        // A custom game counts nowhere, whatever happened in it.
        let mut custom = game(json!(105), 10, 266, true, 50, 0, 50);
        custom["gameType"] = json!("CUSTOM_GAME");
        games.push(custom);
        fake.gets.insert(HISTORY_PATH.to_string(), json!({"games": {"games": games}}).to_string());
        let me = lookup(&fake, "", &names).unwrap();
        let matches = me["matches"].as_array().unwrap();
        assert_eq!(matches.iter().map(|m| m.get("match_id").cloned()).collect::<Vec<_>>(), vec![Some(json!(101)), Some(json!(102)), Some(json!(103)), Some(json!(104)), None, None]);
        assert_eq!(
            me["champions"],
            json!([
                // (5+7 + 1+3 + 10+0) / 5 deaths.
                {"champion_id": 266, "champion": "Aatrox", "games": 3, "wins": 2, "losses": 1, "kda": 5.2},
                // No deaths at all counts as one.
                {"champion_id": 1, "champion": "Annie", "games": 2, "wins": 1, "losses": 1, "kda": 10.0},
                {"champion_id": 77, "champion": "#77", "games": 1, "wins": 0, "losses": 1, "kda": 0.3},
            ])
        );
        assert_eq!(me["recent"], json!({"wins": 3, "losses": 3}));
    }

    #[test]
    fn lookup_lists_at_most_eight_champions_and_none_without_games() {
        let mut fake = in_game("None");
        // Ten champions; champion 10 twice, the rest once, newest first.
        let games: Vec<Value> = (1..=11).map(|i| json!({"gameId": i, "gameCreation": 100 - i, "participants": [{"championId": i.min(10), "stats": {"win": true}}]})).collect();
        fake.gets.insert(HISTORY_PATH.to_string(), json!({"games": {"games": games}}).to_string());
        let champions = lookup(&fake, "", &names).unwrap()["champions"].clone();
        let ids: Vec<i64> = champions.as_array().unwrap().iter().map(|c| c["champion_id"].as_i64().unwrap()).collect();
        // Most played first, then the more recently played.
        assert_eq!(ids, vec![10, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(champions[0], json!({"champion_id": 10, "champion": "#10", "games": 2, "wins": 2, "losses": 0, "kda": 0.0}));
        // Only custom games, or none: an empty list. No history at all: no list.
        fake.gets.insert(HISTORY_PATH.to_string(), r#"{"games":{"games":[{"gameType":"CUSTOM_GAME","participants":[{"championId":1,"stats":{"win":true}}]}]}}"#.to_string());
        assert_eq!(lookup(&fake, "", &names).unwrap()["champions"], json!([]));
        fake.gets.remove(HISTORY_PATH);
        assert!(lookup(&fake, "", &names).unwrap().get("champions").is_none());
    }

    #[test]
    fn scouting_rows_stay_small() {
        let fake = in_game("InProgress");
        let rows = step(&fake, &mut None, 10, &names);
        assert_eq!(rows["loading"], 0);
        assert!(rows["mine"][0].get("champions").is_none() && rows["mine"][0].get("matches").is_none());
    }

    #[test]
    fn lookup_refuses_bad_ids() {
        let fake = in_game("None");
        for bad in ["NoTag", "#NA1", "Name#", "Ghost#NA1"] {
            assert!(lookup(&fake, bad, &names).is_err(), "{bad}");
        }
    }
}

#[cfg(test)]
mod custom_games {
    use super::*;

    struct One(String);
    impl Lcu for One {
        fn get(&self, path: &str) -> Result<(u16, String), String> {
            Ok(if path.contains("match-history") { (200, self.0.clone()) } else { (404, "{}".to_string()) })
        }
        fn post(&self, _: &str, _: &str) -> Result<(u16, String), String> {
            panic!("lookups never write")
        }
        fn put(&self, _: &str, _: &str) -> Result<(u16, String), String> {
            panic!("lookups never write")
        }
        fn patch(&self, _: &str, _: &str) -> Result<(u16, String), String> {
            panic!("lookups never write")
        }
    }

    #[test]
    fn practice_and_custom_games_are_not_counted_as_losses() {
        let fake = One(
            r#"{"games":{"games":[
                {"queueId":3140,"gameMode":"PRACTICETOOL","gameType":"CUSTOM_GAME","gameCreation":3,"participants":[{"championId":1,"stats":{"win":false}}]},
                {"queueId":2400,"gameMode":"KIWI","gameType":"MATCHED_GAME","gameCreation":2,"participants":[{"championId":1,"stats":{"win":true}}]}]}}"#
                .to_string(),
        );
        let p = profile(&fake, "someone-1", None, &|id| format!("#{id}"));
        assert_eq!(p["recent"], json!({"wins": 1, "losses": 0}));
        assert_eq!(p["matches"].as_array().unwrap().len(), 1);
        assert_eq!(p["matches"][0]["queue"], "ARAM: Mayhem");
    }
}
