//! What the page shows, and the writes: putting a rune page and the
//! summoner spells in the client. Nothing here ever deletes a rune page.

use crate::lcu::Lcu;
use crate::statics::{Rec, Statics, SUMMONERS_RIFT};
use serde_json::{json, Value};
use std::sync::Arc;

pub const PAGE_PREFIX: &str = "lane-check:";
/// Pages written under the tool's earlier name are still ours to replace.
pub const OLD_PAGE_PREFIX: &str = "lol-check:";

fn is_ours(name: &str) -> bool {
    name.starts_with(PAGE_PREFIX) || name.starts_with(OLD_PAGE_PREFIX)
}

const PAGES: &str = "/lol-perks/v1/pages";
const CHAMP_SELECT: &str = "/lol-champ-select/v1/session";
const INVENTORY: &str = "/lol-perks/v1/inventory";

struct Pick {
    champion: i64,
    position: String,
    map: i64,
    /// The map was read from the client just now, not assumed.
    map_known: bool,
    /// The champion is final, not just hovered.
    locked: bool,
    /// The summoner spells the player has on the two keys now.
    spells: (i64, i64),
}

pub(crate) fn get_json(lcu: &dyn Lcu, path: &str) -> Option<Value> {
    match lcu.get(path) {
        Ok((200, body)) => serde_json::from_str(&body).ok(),
        _ => None,
    }
}

fn is_ok(status: u16) -> bool {
    (200..300).contains(&status)
}

/// Locked: the player has a champion and either finished a pick action, or
/// the mode has no pick action for them at all (ARAM and the like).
fn is_locked(session: &Value, cell: i64, champion_id: i64) -> bool {
    if champion_id <= 0 {
        return false;
    }
    let mut any = false;
    let groups = session.get("actions").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    for action in groups.iter().filter_map(Value::as_array).flatten() {
        let mine = action.get("actorCellId").and_then(Value::as_i64) == Some(cell);
        if mine && action.get("type").and_then(Value::as_str) == Some("pick") {
            if action.get("completed").and_then(Value::as_bool) == Some(true) {
                return true;
            }
            any = true;
        }
    }
    !any
}

/// One read of champion select. Only `Gone` and `NoPick` are facts about
/// the client; `Unknown` (no answer, an error status, an unreadable body)
/// says nothing and must not change anything.
enum Read {
    Pick(Pick),
    /// The session answered and the local player has no champion.
    NoPick,
    /// The client says there is no champion select (HTTP 404).
    Gone,
    Unknown,
}

/// The local player's champion (locked, or hovered), position and map.
/// When the map cannot be read, `last_map` is used, and Summoner's Rift
/// only when no map was ever known.
fn read_pick(lcu: &dyn Lcu, last_map: Option<i64>) -> Read {
    let session: Value = match lcu.get(CHAMP_SELECT) {
        Ok((200, body)) => match serde_json::from_str(&body) {
            Ok(session) => session,
            Err(_) => return Read::Unknown,
        },
        Ok((404, _)) => return Read::Gone,
        _ => return Read::Unknown,
    };
    let me = session.get("localPlayerCellId").and_then(Value::as_i64).and_then(|cell| {
        let team = session.get("myTeam")?.as_array()?;
        Some((cell, team.iter().find(|p| p.get("cellId").and_then(Value::as_i64) == Some(cell))?))
    });
    let Some((cell, me)) = me else { return Read::NoPick };
    let id = |key: &str| me.get(key).and_then(Value::as_i64).unwrap_or(0);
    let champion = if id("championId") > 0 { id("championId") } else { id("championPickIntent") };
    if champion <= 0 {
        return Read::NoPick;
    }
    let position = me.get("assignedPosition").and_then(Value::as_str).unwrap_or("").to_string();
    let map_read = get_json(lcu, "/lol-gameflow/v1/session").and_then(|s| s.get("map")?.get("id")?.as_i64());
    Read::Pick(Pick {
        champion,
        position,
        map: map_read.or(last_map).unwrap_or(SUMMONERS_RIFT),
        map_known: map_read.is_some(),
        locked: is_locked(&session, cell, id("championId")),
        spells: (id("spell1Id"), id("spell2Id")),
    })
}

fn current_pick(lcu: &dyn Lcu) -> Option<Pick> {
    match read_pick(lcu, None) {
        Read::Pick(pick) => Some(pick),
        _ => None,
    }
}

fn page_json(statics: &Statics, rec: &Rec) -> Value {
    json!({
        "primary": statics.style(rec.primary_perk_style_id),
        "secondary": statics.style(rec.secondary_perk_style_id),
        "runes": rec.perk_ids.iter().map(|id| statics.perk(*id)).collect::<Vec<_>>(),
        "spells": rec.summoner_spell_ids.iter().map(|id| statics.spell(*id)).collect::<Vec<_>>(),
        // Ids for the icons, in the same order as the names above.
        "primary_id": rec.primary_perk_style_id,
        "secondary_id": rec.secondary_perk_style_id,
        "rune_ids": rec.perk_ids,
        "spell_ids": rec.summoner_spell_ids,
    })
}

/// Stats-site pages for a champion, opened in the browser by the user.
fn links(alias: Option<String>) -> Vec<Value> {
    let Some(alias) = alias else { return Vec::new() };
    vec![
        json!({"name": "U.GG build", "url": format!("https://u.gg/lol/champions/{alias}/build")}),
        json!({"name": "Lolalytics build", "url": format!("https://lolalytics.com/lol/{alias}/build/")}),
        json!({"name": "Counters", "url": format!("https://u.gg/lol/champions/{alias}/counter")}),
    ]
}

/// `statics` is only called when a champion is picked, so nothing is
/// fetched or held in memory until it is needed. `you` gives the player's
/// own record on a champion (see `scout::Mine::on`), or None when it is
/// not known; it is only called for the champion picked, and must answer
/// at once: this runs on every page update.
pub fn build_state(lcu: Option<&dyn Lcu>, statics: &dyn Fn() -> Result<Arc<Statics>, String>, you: &dyn Fn(i64) -> Option<Value>) -> Value {
    let Some(lcu) = lcu else { return json!({"client": "closed"}) };
    let Some(phase) = get_json(lcu, "/lol-gameflow/v1/gameflow-phase").and_then(|v| v.as_str().map(str::to_string)) else {
        return json!({"client": "starting"});
    };
    let mut state = json!({"client": "connected", "phase": phase});
    if let Some(s) = get_json(lcu, "/lol-summoner/v1/current-summoner") {
        let text = |key: &str| s.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        state["summoner"] = json!({
            "name": text("gameName"),
            "tag": text("tagLine"),
            "level": s.get("summonerLevel").and_then(Value::as_i64).unwrap_or(0),
        });
    }
    if phase != "ChampSelect" {
        return state;
    }
    let Some(pick) = current_pick(lcu) else { return state };
    match statics() {
        Ok(statics) => {
            let pages: Vec<Value> = statics.pick(pick.champion, pick.map, &pick.position).into_iter().map(|r| page_json(&statics, r)).collect();
            state["pick"] = json!({
                "champion": statics.champion(pick.champion),
                "champion_id": pick.champion,
                "position": pick.position.to_ascii_uppercase(),
                "locked": pick.locked,
                "links": links(statics.alias(pick.champion)),
                "pages": pages,
            });
            if let Some(you) = you(pick.champion) {
                state["pick"]["you"] = you;
            }
        }
        Err(e) => state["problem"] = json!(format!("Rune data is not available: {e}")),
    }
    state
}

/// A rune page in the client that the player is allowed to change.
struct Page {
    id: i64,
    name: String,
    current: bool,
    /// False for an empty or broken page: the best one to overwrite.
    valid: bool,
}

fn editable_pages(pages: &Value) -> Vec<Page> {
    let list = pages.as_array().map(Vec::as_slice).unwrap_or(&[]);
    list.iter()
        .filter(|p| p.get("isEditable").and_then(Value::as_bool) != Some(false))
        .filter(|p| p.get("isTemporary").and_then(Value::as_bool) != Some(true))
        .filter_map(|p| {
            Some(Page {
                id: p.get("id")?.as_i64()?,
                name: p.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                current: p.get("current").and_then(Value::as_bool) == Some(true),
                valid: p.get("isValid").and_then(Value::as_bool) != Some(false),
            })
        })
        .collect()
}

fn refused(text: &str) -> String {
    let reason = serde_json::from_str::<Value>(text).ok().and_then(|v| v.get("message")?.as_str().map(str::to_string)).unwrap_or_default();
    format!("The client refused the rune page. {reason}").trim().to_string()
}

/// Overwrites page `id` in place and makes it the current page.
fn put_page(lcu: &dyn Lcu, id: i64, body: &str) -> Result<(), String> {
    match lcu.put(&format!("{PAGES}/{id}"), body)? {
        (status, _) if is_ok(status) => {
            let _ = lcu.put("/lol-perks/v1/currentpage", &id.to_string());
            Ok(())
        }
        (_, text) => Err(refused(&text)),
    }
}

/// Sets the two recommended spells, each kept on the key the player
/// already has it on. Returns the names in key order, or None on failure.
fn set_spells(lcu: &dyn Lcu, statics: &Statics, rec: &Rec, current: (i64, i64)) -> Option<String> {
    let (mut a, mut b) = (rec.summoner_spell_ids[0], rec.summoner_spell_ids[1]);
    if current.1 == a || current.0 == b {
        std::mem::swap(&mut a, &mut b);
    }
    let body = json!({"spell1Id": a, "spell2Id": b});
    match lcu.patch("/lol-champ-select/v1/session/my-selection", &body.to_string()) {
        Ok((status, _)) if is_ok(status) => Some(format!("{}, {}", statics.spell(a), statics.spell(b))),
        _ => None,
    }
}

/// Every rune page slot the player owns is taken, so a new page cannot be
/// added. `own` is the number of the player's own pages. When the inventory
/// cannot be read, the client's own words decide.
fn slots_full(lcu: &dyn Lcu, own: usize, refusal: &str) -> bool {
    match get_json(lcu, INVENTORY).and_then(|v| v.get("ownedPageCount")?.as_u64()) {
        Some(owned) => own as u64 >= owned,
        None => refusal.to_ascii_lowercase().contains("max"),
    }
}

/// Puts recommended page `index` in the client as the current rune page and
/// sets the recommended summoner spells. Returns a plain sentence for the
/// user. Pages are replaced in place; nothing is ever deleted.
/// `expected_champion` is the champion name the user was looking at when
/// they chose the page; when the pick is another champion by now, nothing
/// is written.
pub fn apply_page(lcu: &dyn Lcu, statics: &Statics, index: usize, expected_champion: Option<&str>) -> Result<String, String> {
    let pick = current_pick(lcu).ok_or("No champion is picked in champion select right now.")?;
    if expected_champion.is_some_and(|expected| expected != statics.champion(pick.champion)) {
        return Err("The champion changed. Pick the page again.".to_string());
    }
    apply_pick(lcu, statics, &pick, index)
}

fn apply_pick(lcu: &dyn Lcu, statics: &Statics, pick: &Pick, index: usize) -> Result<String, String> {
    let recs = statics.pick(pick.champion, pick.map, &pick.position);
    if recs.is_empty() {
        return Err(format!("There is no recommended rune page for {}.", statics.champion(pick.champion)));
    }
    let rec = recs.get(index).ok_or("That rune page is no longer on the list.")?;
    let name = format!("{PAGE_PREFIX} {} {}", statics.champion(pick.champion), pick.position.to_ascii_uppercase());
    let name = name.trim().to_string();
    let body = json!({
        "name": name,
        "primaryStyleId": rec.primary_perk_style_id,
        "subStyleId": rec.secondary_perk_style_id,
        "selectedPerkIds": rec.perk_ids,
        "current": true,
    })
    .to_string();

    let pages = get_json(lcu, PAGES).ok_or("Could not read the rune pages from the client.")?;
    let editable = editable_pages(&pages);
    let mut replaced: Option<String> = None;
    if let Some(ours) = editable.iter().find(|p| is_ours(&p.name)) {
        put_page(lcu, ours.id, &body)?;
    } else {
        let (status, text) = lcu.post(PAGES, &body)?;
        if !is_ok(status) {
            // Refused for any reason but full slots: the user's pages stay as they are.
            if !slots_full(lcu, editable.len(), &text) {
                return Err(refused(&text));
            }
            // No free slot: overwrite a page in place. An empty or broken
            // page goes first, then the selected one.
            let Some(target) = editable.iter().find(|p| !p.valid).or(editable.iter().find(|p| p.current)).or(editable.first()) else {
                return Err(format!("{} No rune page in the client can be changed either.", refused(&text)));
            };
            put_page(lcu, target.id, &body)?;
            replaced = Some(target.name.clone());
        }
    }

    let mut sentence = match replaced {
        Some(old) if old.trim().is_empty() => format!("Rune page set: {name} (replaced an unnamed page)."),
        Some(old) => format!("Rune page set: {name} (replaced \"{old}\")."),
        None => format!("Rune page set: {name}."),
    };
    if rec.summoner_spell_ids.len() == 2 {
        match set_spells(lcu, statics, rec, pick.spells) {
            Some(names) => sentence.push_str(&format!(" Summoner spells: {names}.")),
            None => sentence.push_str(" Summoner spells were not changed."),
        }
    }
    Ok(sentence)
}

/// Remembers which lock-in was already handled, so each one is applied once.
#[derive(Default)]
pub struct Auto {
    pub last_message: Option<String>,
    /// The lock-in that auto-apply already handled.
    last_key: Option<String>,
    /// The pick the user applied a page for by hand. Auto-apply leaves it
    /// alone until this champion select ends.
    manual_key: Option<String>,
    /// A manual apply whose pick could not be read: the next pick that can
    /// be read is taken as the manual one.
    manual_pending: bool,
    /// The last map the client reported in this champion select.
    map: Option<i64>,
}

fn key_of(pick: &Pick) -> String {
    format!("{}|{}|{}", pick.champion, pick.position.to_ascii_uppercase(), pick.map)
}

impl Auto {
    /// Call after a successful manual apply: auto-apply then makes no write
    /// for that champion, position and map, whether the lock-in came before
    /// or comes later.
    pub fn note_manual(&mut self, lcu: &dyn Lcu) {
        match read_pick(lcu, self.map) {
            Read::Pick(pick) => {
                if pick.map_known {
                    self.map = Some(pick.map);
                }
                self.manual_key = Some(key_of(&pick));
                self.manual_pending = false;
            }
            Read::Unknown => self.manual_pending = true,
            Read::NoPick | Read::Gone => {}
        }
    }
}

/// Applies the first recommended page once per lock-in (champion, position
/// and map). A page the user picks by hand, before or after the lock-in, is
/// left alone. A read that fails changes nothing: only the client saying
/// there is no champion select, or no locked champion, forgets the lock-in.
/// `statics` is only called when an apply is due.
pub fn auto_apply(lcu: &dyn Lcu, auto: &mut Auto, statics: &dyn Fn() -> Result<Arc<Statics>, String>) {
    let pick = match read_pick(lcu, auto.map) {
        Read::Pick(pick) => pick,
        Read::NoPick => {
            auto.last_key = None;
            return;
        }
        Read::Gone => {
            *auto = Auto { last_message: auto.last_message.take(), ..Auto::default() };
            return;
        }
        Read::Unknown => return,
    };
    if pick.map_known {
        auto.map = Some(pick.map);
    }
    let key = key_of(&pick);
    if auto.manual_pending {
        auto.manual_pending = false;
        auto.manual_key = Some(key.clone());
    }
    if !pick.locked {
        auto.last_key = None;
        return;
    }
    if auto.manual_key.as_deref() == Some(key.as_str()) || auto.last_key.as_deref() == Some(key.as_str()) {
        return;
    }
    auto.last_key = Some(key);
    // Same as `apply_page` with no expected champion, on the pick just read.
    auto.last_message = Some(match statics() {
        Ok(statics) => apply_pick(lcu, &statics, &pick, 0).unwrap_or_else(|e| e),
        Err(e) => format!("Rune data is not available: {e}"),
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn pages_from_the_earlier_name_are_still_ours() {
        assert!(super::is_ours("lol-check: Aatrox TOP"));
        assert!(super::is_ours("lane-check: Aatrox TOP"));
        assert!(!super::is_ours("U.GG - Alistar"));
    }

    use super::*;
    use crate::statics::tests::sample;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    const FLASH: i64 = 4;
    const IGNITE: i64 = 14;

    #[derive(Default)]
    struct Fake {
        gets: HashMap<&'static str, (u16, String)>,
        post_answer: (u16, String),
        put_answer: (u16, String),
        patch_answer: (u16, String),
        calls: RefCell<Vec<String>>,
        /// Paths whose GET gets no answer at all (a timeout).
        no_answer: Vec<&'static str>,
    }

    impl Lcu for Fake {
        fn get(&self, path: &str) -> Result<(u16, String), String> {
            self.calls.borrow_mut().push(format!("GET {path}"));
            if self.no_answer.contains(&path) {
                return Err("the League client did not answer".to_string());
            }
            Ok(self.gets.get(path).cloned().unwrap_or((404, "{}".to_string())))
        }
        fn post(&self, path: &str, body: &str) -> Result<(u16, String), String> {
            self.calls.borrow_mut().push(format!("POST {path} {body}"));
            Ok(self.post_answer.clone())
        }
        fn put(&self, path: &str, body: &str) -> Result<(u16, String), String> {
            self.calls.borrow_mut().push(format!("PUT {path} {body}"));
            Ok(self.put_answer.clone())
        }
        fn patch(&self, path: &str, body: &str) -> Result<(u16, String), String> {
            self.calls.borrow_mut().push(format!("PATCH {path} {body}"));
            Ok(self.patch_answer.clone())
        }
    }

    impl Fake {
        /// Every request that is not a read.
        fn writes(&self) -> Vec<String> {
            let calls = self.calls.borrow();
            calls.iter().filter(|c| !c.starts_with("GET")).cloned().collect()
        }
        fn body_of(&self, prefix: &str) -> Value {
            let writes = self.writes();
            let call = writes.iter().find(|c| c.starts_with(prefix)).unwrap_or_else(|| panic!("no {prefix} in {writes:?}"));
            serde_json::from_str(call[prefix.len()..].trim()).unwrap()
        }
        fn session(&mut self, me: Value, actions: Option<Value>) {
            let mut player = json!({"cellId": 2, "assignedPosition": "top"});
            for (k, v) in me.as_object().unwrap() {
                player[k] = v.clone();
            }
            let mut session = json!({"localPlayerCellId": 2, "myTeam": [{"cellId": 1, "championId": 1, "assignedPosition": "middle"}, player]});
            if let Some(actions) = actions {
                session["actions"] = actions;
            }
            self.gets.insert(CHAMP_SELECT, (200, session.to_string()));
        }
        fn pages(&mut self, pages: Value) {
            self.gets.insert(PAGES, (200, pages.to_string()));
        }
    }

    /// Champion select with no pick actions (so a champion id counts as
    /// locked), one free slot, one page of ours and pages that must not change.
    fn in_champ_select(champion: i64, intent: i64) -> Fake {
        let ok = (200, "{}".to_string());
        let mut fake = Fake { post_answer: ok.clone(), put_answer: ok.clone(), patch_answer: (204, String::new()), ..Default::default() };
        fake.gets.insert("/lol-gameflow/v1/gameflow-phase", (200, "\"ChampSelect\"".to_string()));
        fake.gets.insert("/lol-summoner/v1/current-summoner", (200, r#"{"gameName":"Player","tagLine":"NA1","summonerLevel":42}"#.to_string()));
        fake.gets.insert("/lol-gameflow/v1/session", (200, r#"{"map":{"id":11}}"#.to_string()));
        fake.session(json!({"championId": champion, "championPickIntent": intent}), None);
        fake.pages(json!([
            {"id": 10, "name": "My own page", "isEditable": true, "current": true},
            {"id": 11, "name": "lane-check: Old", "isEditable": true},
            {"id": 12, "name": "lane-check: preset", "isEditable": false},
        ]));
        fake
    }

    /// Pages with none of ours: a preset, a temporary one, and two of the user's.
    fn user_pages() -> Value {
        json!([
            {"id": 1, "name": "Preset", "isEditable": false, "current": false},
            {"id": 2, "name": "Temp", "isEditable": true, "isTemporary": true},
            {"id": 3, "name": "First page", "isEditable": true, "current": false},
            {"id": 4, "name": "My page", "isEditable": true, "current": true},
        ])
    }

    fn full() -> (u16, String) {
        (400, r#"{"message":"Max pages reached"}"#.to_string())
    }

    fn pick_action(cell: i64, completed: bool) -> Value {
        json!({"actorCellId": cell, "type": "pick", "completed": completed})
    }

    fn statics() -> Result<Arc<Statics>, String> {
        Ok(Arc::new(sample()))
    }

    /// No record of the player's own is known.
    fn nobody(_: i64) -> Option<Value> {
        None
    }

    #[test]
    fn closed_client() {
        assert_eq!(build_state(None, &statics, &nobody), json!({"client": "closed"}));
    }

    #[test]
    fn client_that_does_not_answer_yet_is_starting() {
        let fake = Fake::default();
        assert_eq!(build_state(Some(&fake), &statics, &nobody)["client"], "starting");
    }

    #[test]
    fn lobby_shows_summoner_and_never_loads_statics() {
        let mut fake = in_champ_select(266, 0);
        fake.gets.insert("/lol-gameflow/v1/gameflow-phase", (200, "\"Lobby\"".to_string()));
        let state = build_state(Some(&fake), &|| panic!("statics must not load outside champion select"), &|_| panic!("no record is asked for outside champion select"));
        assert_eq!(state["phase"], "Lobby");
        assert_eq!(state["summoner"]["name"], "Player");
        assert_eq!(state["summoner"]["level"], 42);
        assert!(state.get("pick").is_none());
    }

    #[test]
    fn champ_select_lists_pages_for_the_locked_champion() {
        let fake = in_champ_select(266, 0);
        let state = build_state(Some(&fake), &statics, &nobody);
        assert_eq!(state["pick"]["champion"], "Aatrox");
        assert_eq!(state["pick"]["position"], "TOP");
        let pages = state["pick"]["pages"].as_array().unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0]["primary"], "Precision");
        assert_eq!(pages[0]["runes"], json!(["Conqueror", "Bone Plating"]));
        assert_eq!(pages[0]["spells"], json!(["Flash", "Ignite"]));
        // The ids the page needs for icons, in the same order as the names.
        assert_eq!(state["pick"]["champion_id"], 266);
        assert_eq!((&pages[0]["primary_id"], &pages[0]["secondary_id"]), (&json!(8000), &json!(8400)));
        assert_eq!(pages[0]["rune_ids"], json!([8010, 8473]));
        assert_eq!(pages[0]["spell_ids"], json!([FLASH, IGNITE]));
        assert_eq!(pages[1]["rune_ids"], json!([8010, 8139]));
        assert_eq!(pages[1]["secondary_id"], 8100);
        assert!(fake.writes().is_empty());
    }

    #[test]
    fn the_pick_carries_your_record_on_that_champion_when_it_is_known() {
        let asked = RefCell::new(Vec::new());
        let known = |champion: i64| {
            asked.borrow_mut().push(champion);
            Some(json!({"games": 3, "wins": 2, "losses": 1, "mastery_level": 7, "mastery_points": 123456}))
        };
        let fake = in_champ_select(266, 0);
        let state = build_state(Some(&fake), &statics, &known);
        assert_eq!(state["pick"]["you"], json!({"games": 3, "wins": 2, "losses": 1, "mastery_level": 7, "mastery_points": 123456}));
        // Asked about the picked champion only, and a hovered one counts too.
        let hovered = in_champ_select(0, 266);
        assert_eq!(build_state(Some(&hovered), &statics, &known)["pick"]["you"]["games"], 3);
        assert_eq!(*asked.borrow(), vec![266, 266]);
        // Not known: left out, and the rest of the pick is as before.
        let state = build_state(Some(&fake), &statics, &nobody);
        assert!(state["pick"].get("you").is_none());
        assert_eq!(state["pick"]["champion"], "Aatrox");
        // No pick, or no rune data: nothing is asked.
        let never = |_: i64| -> Option<Value> { panic!("no record is asked for without a pick") };
        let none = in_champ_select(0, 0);
        assert!(build_state(Some(&none), &statics, &never).get("pick").is_none());
        assert!(fake.writes().is_empty() && hovered.writes().is_empty());
    }

    #[test]
    fn hovered_champion_counts_and_no_champion_shows_no_pick() {
        let hovered = in_champ_select(0, 266);
        let state = build_state(Some(&hovered), &statics, &nobody);
        assert_eq!(state["pick"]["champion"], "Aatrox");
        assert_eq!(state["pick"]["locked"], false);
        let none = in_champ_select(0, 0);
        assert!(build_state(Some(&none), &statics, &nobody).get("pick").is_none());
    }

    #[test]
    fn statics_failure_is_reported() {
        let fake = in_champ_select(266, 0);
        let state = build_state(Some(&fake), &|| Err("offline".to_string()), &nobody);
        assert!(state["problem"].as_str().unwrap().contains("offline"));
    }

    #[test]
    fn locked_follows_the_players_own_pick_action() {
        let locked = |me: Value, actions: Option<Value>| {
            let mut fake = in_champ_select(0, 0);
            fake.session(me, actions);
            build_state(Some(&fake), &statics, &nobody)["pick"]["locked"].clone()
        };
        let champion = json!({"championId": 266});
        // Draft: the champion id is set while hovering; only a completed pick locks.
        assert_eq!(locked(champion.clone(), Some(json!([[pick_action(2, false)]]))), false);
        assert_eq!(locked(champion.clone(), Some(json!([[pick_action(1, true)], [pick_action(2, true)]]))), true);
        // Someone else's completed pick and the player's own completed ban do not count.
        let ban = json!({"actorCellId": 2, "type": "ban", "completed": true});
        assert_eq!(locked(champion.clone(), Some(json!([[ban, pick_action(1, true)], [pick_action(2, false)]]))), false);
        // No pick action for the player at all (ARAM): having a champion is enough.
        assert_eq!(locked(champion.clone(), None), true);
        assert_eq!(locked(champion.clone(), Some(json!([]))), true);
        assert_eq!(locked(champion, Some(json!([[pick_action(1, false)]]))), true);
        // Only an intent, never a champion: not locked.
        assert_eq!(locked(json!({"championId": 0, "championPickIntent": 266}), None), false);
    }

    #[test]
    fn links_are_https_and_use_the_alias() {
        let fake = in_champ_select(266, 0);
        let state = build_state(Some(&fake), &statics, &nobody);
        assert_eq!(
            state["pick"]["links"],
            json!([
                {"name": "U.GG build", "url": "https://u.gg/lol/champions/aatrox/build"},
                {"name": "Lolalytics build", "url": "https://lolalytics.com/lol/aatrox/build/"},
                {"name": "Counters", "url": "https://u.gg/lol/champions/aatrox/counter"},
            ])
        );
        for link in state["pick"]["links"].as_array().unwrap() {
            assert!(link["url"].as_str().unwrap().starts_with("https://"));
        }
    }

    #[test]
    fn no_alias_means_no_links() {
        assert!(links(None).is_empty());
        // Champion 1 has no alias in the sample data.
        let mut fake = in_champ_select(0, 0);
        fake.session(json!({"championId": 1}), None);
        assert_eq!(build_state(Some(&fake), &statics, &nobody)["pick"]["links"], json!([]));
    }

    #[test]
    fn apply_updates_our_own_page_in_place_without_a_post() {
        let fake = in_champ_select(266, 0);
        let sentence = apply_page(&fake, &sample(), 1, None).unwrap();
        assert_eq!(sentence, "Rune page set: lane-check: Aatrox TOP. Summoner spells: Flash, Ignite.");
        let writes = fake.writes();
        assert_eq!(writes.len(), 3, "{writes:?}");
        assert!(writes[0].starts_with("PUT /lol-perks/v1/pages/11 "));
        assert_eq!(writes[1], "PUT /lol-perks/v1/currentpage 11");
        assert!(writes[2].starts_with("PATCH "));
        let body = fake.body_of("PUT /lol-perks/v1/pages/11 ");
        assert_eq!(body["name"], "lane-check: Aatrox TOP");
        assert_eq!(body["selectedPerkIds"], json!([8010, 8139]));
        assert_eq!(body["primaryStyleId"], 8000);
        assert_eq!(body["subStyleId"], 8100);
        assert_eq!(body["current"], true);
    }

    #[test]
    fn apply_posts_a_new_page_when_a_slot_is_free() {
        let mut fake = in_champ_select(266, 0);
        fake.pages(user_pages());
        let sentence = apply_page(&fake, &sample(), 0, None).unwrap();
        assert_eq!(sentence, "Rune page set: lane-check: Aatrox TOP. Summoner spells: Flash, Ignite.");
        let writes = fake.writes();
        assert_eq!(writes.len(), 2, "{writes:?}");
        assert!(writes[1].starts_with("PATCH "));
        let body = fake.body_of("POST /lol-perks/v1/pages ");
        assert_eq!(body["name"], "lane-check: Aatrox TOP");
        assert_eq!(body["selectedPerkIds"], json!([8010, 8473]));
        assert_eq!(body["current"], true);
    }

    #[test]
    fn apply_overwrites_the_current_page_when_slots_are_full_and_names_it() {
        let mut fake = in_champ_select(266, 0);
        fake.pages(user_pages());
        fake.post_answer = full();
        let sentence = apply_page(&fake, &sample(), 0, None).unwrap();
        assert_eq!(sentence, "Rune page set: lane-check: Aatrox TOP (replaced \"My page\"). Summoner spells: Flash, Ignite.");
        let puts: Vec<String> = fake.writes().into_iter().filter(|c| c.starts_with("PUT")).collect();
        assert_eq!(puts.len(), 2, "{puts:?}");
        assert!(puts[0].starts_with("PUT /lol-perks/v1/pages/4 "));
        assert_eq!(puts[1], "PUT /lol-perks/v1/currentpage 4");
        assert_eq!(fake.body_of("PUT /lol-perks/v1/pages/4 ")["selectedPerkIds"], json!([8010, 8473]));
    }

    #[test]
    fn apply_overwrites_an_empty_page_before_the_selected_one() {
        let mut fake = in_champ_select(266, 0);
        fake.pages(json!([
            {"id": 1, "name": "My main page", "current": true, "isValid": true},
            {"id": 2, "name": "", "isValid": false},
        ]));
        fake.post_answer = full();
        let sentence = apply_page(&fake, &sample(), 0, None).unwrap();
        assert!(sentence.contains("(replaced an unnamed page)"), "{sentence}");
        let puts: Vec<String> = fake.writes().into_iter().filter(|c| c.starts_with("PUT")).collect();
        assert!(puts[0].starts_with("PUT /lol-perks/v1/pages/2 "));
        assert_eq!(puts[1], "PUT /lol-perks/v1/currentpage 2");
    }

    #[test]
    fn apply_overwrites_the_first_editable_page_when_the_current_one_is_not_editable() {
        let mut fake = in_champ_select(266, 0);
        fake.pages(json!([
            {"id": 1, "name": "Preset", "isEditable": false, "current": true},
            {"id": 2, "name": "Temp", "isTemporary": true},
            {"name": "No id"},
            {"id": 3, "name": "First page"},
            {"id": 4, "name": "My page"},
        ]));
        fake.post_answer = full();
        let sentence = apply_page(&fake, &sample(), 0, None).unwrap();
        assert!(sentence.contains("(replaced \"First page\")"), "{sentence}");
        let puts: Vec<String> = fake.writes().into_iter().filter(|c| c.starts_with("PUT")).collect();
        assert!(puts[0].starts_with("PUT /lol-perks/v1/pages/3 "));
        assert_eq!(puts[1], "PUT /lol-perks/v1/currentpage 3");
        assert_eq!(puts.len(), 2);
    }

    #[test]
    fn non_editable_pages_are_never_touched_even_when_they_carry_our_name() {
        let mut fake = in_champ_select(266, 0);
        fake.pages(json!([
            {"id": 12, "name": "lane-check: preset", "isEditable": false, "current": true},
            {"id": 13, "name": "lane-check: temp", "isTemporary": true},
        ]));
        fake.post_answer = full();
        let error = apply_page(&fake, &sample(), 0, None).unwrap_err();
        assert!(error.contains("No rune page in the client can be changed"), "{error}");
        assert!(error.contains("Max pages reached"), "{error}");
        assert!(!error.to_ascii_lowercase().contains("delete"), "{error}");
        // The POST was tried; nothing else was written, spells included.
        let writes = fake.writes();
        assert_eq!(writes.len(), 1, "{writes:?}");
        assert!(writes[0].starts_with("POST "));
    }

    #[test]
    fn apply_reports_a_refused_overwrite() {
        let mut fake = in_champ_select(266, 0);
        fake.put_answer = (500, r#"{"message":"Nope"}"#.to_string());
        assert_eq!(apply_page(&fake, &sample(), 0, None).unwrap_err(), "The client refused the rune page. Nope");
        let writes = fake.writes();
        assert_eq!(writes.len(), 1, "{writes:?}");
    }

    #[test]
    fn apply_refuses_a_bad_index_and_no_pick_without_writing() {
        let fake = in_champ_select(266, 0);
        assert!(apply_page(&fake, &sample(), 9, None).is_err());
        let none = in_champ_select(0, 0);
        assert!(apply_page(&none, &sample(), 0, None).is_err());
        let unknown = in_champ_select(999, 0);
        assert!(apply_page(&unknown, &sample(), 0, None).unwrap_err().contains("no recommended rune page"));
        for f in [&fake, &none, &unknown] {
            assert!(f.writes().is_empty());
        }
    }

    #[test]
    fn spells_stay_on_the_key_the_player_has_them_on() {
        let apply = |spell1: i64, spell2: i64| {
            let mut fake = in_champ_select(0, 0);
            fake.session(json!({"championId": 266, "spell1Id": spell1, "spell2Id": spell2}), None);
            let sentence = apply_page(&fake, &sample(), 0, None).unwrap();
            (fake.body_of("PATCH /lol-champ-select/v1/session/my-selection "), sentence)
        };
        let recommended = json!({"spell1Id": FLASH, "spell2Id": IGNITE});
        let swapped = json!({"spell1Id": IGNITE, "spell2Id": FLASH});
        // Already as recommended, or neither spell in place: recommended order.
        assert_eq!(apply(FLASH, IGNITE).0, recommended);
        assert_eq!(apply(6, 7).0, recommended);
        assert_eq!(apply(FLASH, 7).0, recommended);
        // Flash on the second key stays on the second key.
        let (body, sentence) = apply(6, FLASH);
        assert_eq!(body, swapped);
        assert!(sentence.ends_with("Summoner spells: Ignite, Flash."), "{sentence}");
        // Ignite on the first key stays there, and a full swap is kept as is.
        assert_eq!(apply(IGNITE, 7).0, swapped);
        assert_eq!(apply(IGNITE, FLASH).0, swapped);
    }

    #[test]
    fn a_spell_failure_does_not_fail_the_rune_page() {
        let mut fake = in_champ_select(266, 0);
        fake.patch_answer = (500, "{}".to_string());
        assert_eq!(apply_page(&fake, &sample(), 0, None).unwrap(), "Rune page set: lane-check: Aatrox TOP. Summoner spells were not changed.");
    }

    #[test]
    fn spells_are_only_set_when_exactly_two_are_recommended() {
        let mut texts = crate::statics::tests::sample_texts();
        texts[0] = texts[0].replace("[4,14]", "[4]");
        let one_spell = Statics::from_json(&texts).unwrap();
        let fake = in_champ_select(266, 0);
        assert_eq!(apply_page(&fake, &one_spell, 0, None).unwrap(), "Rune page set: lane-check: Aatrox TOP.");
        assert!(!fake.writes().iter().any(|c| c.starts_with("PATCH")));
    }

    #[test]
    fn auto_applies_once_per_lock_and_leaves_later_hand_picks_alone() {
        let loads = Cell::new(0);
        let counted = || {
            loads.set(loads.get() + 1);
            statics()
        };
        let mut auto = Auto::default();
        let fake = in_champ_select(266, 0);
        auto_apply(&fake, &mut auto, &counted);
        assert_eq!(auto.last_message.as_deref(), Some("Rune page set: lane-check: Aatrox TOP. Summoner spells: Flash, Ignite."));
        let first = fake.writes();
        assert_eq!(first.len(), 3, "{first:?}");
        // Same lock again: no writes, no statics load.
        auto_apply(&fake, &mut auto, &counted);
        auto_apply(&fake, &mut auto, &counted);
        assert_eq!(fake.writes(), first);
        assert_eq!(loads.get(), 1);
    }

    #[test]
    fn auto_waits_for_the_lock_and_loads_no_statics_before_it() {
        let never = || -> Result<Arc<Statics>, String> { panic!("statics must not load before the lock") };
        let mut auto = Auto::default();
        let mut hovering = in_champ_select(0, 0);
        hovering.session(json!({"championId": 266}), Some(json!([[pick_action(2, false)]])));
        let intent = in_champ_select(0, 266);
        let mut lobby = in_champ_select(266, 0);
        lobby.gets.remove(CHAMP_SELECT);
        for fake in [&hovering, &intent, &lobby] {
            auto_apply(fake, &mut auto, &never);
            assert!(fake.writes().is_empty());
        }
        assert!(auto.last_message.is_none());
        // The pick completes: applied.
        let mut locked = in_champ_select(0, 0);
        locked.session(json!({"championId": 266}), Some(json!([[pick_action(2, true)]])));
        auto_apply(&locked, &mut auto, &statics);
        assert_eq!(locked.writes().len(), 3);
    }

    #[test]
    fn auto_applies_again_after_champ_select_ends_or_the_pick_changes() {
        let mut auto = Auto::default();
        let first = in_champ_select(266, 0);
        auto_apply(&first, &mut auto, &statics);
        assert_eq!(first.writes().len(), 3);

        // Champion select ends, then a new one locks the same champion.
        let mut lobby = in_champ_select(266, 0);
        lobby.gets.remove(CHAMP_SELECT);
        auto_apply(&lobby, &mut auto, &statics);
        assert!(lobby.writes().is_empty());
        let again = in_champ_select(266, 0);
        auto_apply(&again, &mut auto, &statics);
        assert_eq!(again.writes().len(), 3);

        // The champion changes without leaving (a trade): handled once, with
        // the reason as the message when there is nothing to apply.
        let other = in_champ_select(999, 0);
        auto_apply(&other, &mut auto, &statics);
        auto_apply(&other, &mut auto, &statics);
        assert!(other.writes().is_empty());
        assert!(auto.last_message.as_deref().unwrap().contains("no recommended rune page"));
        // And back: applied again.
        let back = in_champ_select(266, 0);
        auto_apply(&back, &mut auto, &statics);
        assert_eq!(back.writes().len(), 3);

        // A new position or map is a new key too.
        let mut jungle = in_champ_select(0, 0);
        jungle.session(json!({"championId": 266, "assignedPosition": "jungle"}), None);
        auto_apply(&jungle, &mut auto, &statics);
        assert_eq!(jungle.body_of("PUT /lol-perks/v1/pages/11 ")["name"], "lane-check: Aatrox JUNGLE");
        let mut aram = in_champ_select(0, 0);
        aram.session(json!({"championId": 266, "assignedPosition": "jungle"}), None);
        aram.gets.insert("/lol-gameflow/v1/session", (200, r#"{"map":{"id":12}}"#.to_string()));
        auto_apply(&aram, &mut auto, &statics);
        assert_eq!(aram.body_of("PUT /lol-perks/v1/pages/11 ")["selectedPerkIds"], json!([8010, 9111]));
    }

    const GAMEFLOW: &str = "/lol-gameflow/v1/session";

    #[test]
    fn a_failed_champ_select_read_does_not_forget_the_lock() {
        let mut auto = Auto::default();
        let locked = in_champ_select(266, 0);
        auto_apply(&locked, &mut auto, &statics);
        assert_eq!(locked.writes().len(), 3);

        let never = || -> Result<Arc<Statics>, String> { panic!("a failed read must not lead to an apply") };
        let mut timeout = in_champ_select(266, 0);
        timeout.no_answer.push(CHAMP_SELECT);
        let mut error = in_champ_select(266, 0);
        error.gets.insert(CHAMP_SELECT, (500, "{}".to_string()));
        let mut garbage = in_champ_select(266, 0);
        garbage.gets.insert(CHAMP_SELECT, (200, "not json".to_string()));
        for failed in [&timeout, &error, &garbage] {
            auto_apply(failed, &mut auto, &never);
            assert!(failed.writes().is_empty());
            // The same lock is seen again: nothing is applied a second time.
            let again = in_champ_select(266, 0);
            auto_apply(&again, &mut auto, &never);
            assert!(again.writes().is_empty());
        }

        // A session that answers with the player not locked does forget it.
        let mut hovering = in_champ_select(0, 0);
        hovering.session(json!({"championId": 266}), Some(json!([[pick_action(2, false)]])));
        auto_apply(&hovering, &mut auto, &never);
        let relocked = in_champ_select(266, 0);
        auto_apply(&relocked, &mut auto, &statics);
        assert_eq!(relocked.writes().len(), 3);
    }

    #[test]
    fn a_failed_map_read_keeps_the_last_known_map() {
        let aram = || {
            let mut fake = in_champ_select(266, 0);
            fake.session(json!({"championId": 266, "assignedPosition": "jungle"}), None);
            fake.gets.insert(GAMEFLOW, (200, r#"{"map":{"id":12}}"#.to_string()));
            fake
        };
        let mut auto = Auto::default();
        let first = aram();
        auto_apply(&first, &mut auto, &statics);
        assert_eq!(first.body_of("PUT /lol-perks/v1/pages/11 ")["selectedPerkIds"], json!([8010, 9111]));

        // The map read fails in every way: same key, so nothing is written.
        let never = || -> Result<Arc<Statics>, String> { panic!("a failed map read must not lead to an apply") };
        let mut timeout = aram();
        timeout.no_answer.push(GAMEFLOW);
        let mut error = aram();
        error.gets.insert(GAMEFLOW, (500, "{}".to_string()));
        let mut no_map = aram();
        no_map.gets.insert(GAMEFLOW, (200, "{}".to_string()));
        for failed in [&timeout, &error, &no_map] {
            auto_apply(failed, &mut auto, &never);
            assert!(failed.writes().is_empty());
        }

        // A lock-in whose first map read fails still uses the last known map.
        let mut hovering = aram();
        hovering.session(json!({"championId": 266, "assignedPosition": "jungle"}), Some(json!([[pick_action(2, false)]])));
        auto_apply(&hovering, &mut auto, &never);
        let mut relocked = aram();
        relocked.no_answer.push(GAMEFLOW);
        auto_apply(&relocked, &mut auto, &statics);
        assert_eq!(relocked.body_of("PUT /lol-perks/v1/pages/11 ")["selectedPerkIds"], json!([8010, 9111]));
    }

    #[test]
    fn summoners_rift_is_assumed_only_when_no_map_was_ever_known() {
        let mut auto = Auto::default();
        let mut fake = in_champ_select(266, 0);
        fake.no_answer.push(GAMEFLOW);
        auto_apply(&fake, &mut auto, &statics);
        assert_eq!(fake.body_of("PUT /lol-perks/v1/pages/11 ")["selectedPerkIds"], json!([8010, 8473]));
    }

    #[test]
    fn a_manual_apply_before_the_lock_stops_auto_apply_for_that_pick() {
        let never = || -> Result<Arc<Statics>, String> { panic!("auto-apply must leave a manual pick alone") };
        let mut auto = Auto::default();
        let mut hovering = in_champ_select(0, 0);
        hovering.session(json!({"championId": 266}), Some(json!([[pick_action(2, false)]])));
        apply_page(&hovering, &sample(), 1, Some("Aatrox")).unwrap();
        auto.note_manual(&hovering);
        let by_hand = hovering.writes();
        auto_apply(&hovering, &mut auto, &never);
        assert_eq!(hovering.writes(), by_hand);

        let mut locked = in_champ_select(0, 0);
        locked.session(json!({"championId": 266}), Some(json!([[pick_action(2, true)]])));
        auto_apply(&locked, &mut auto, &never);
        auto_apply(&locked, &mut auto, &never);
        assert!(locked.writes().is_empty());
    }

    #[test]
    fn a_manual_apply_after_the_lock_stops_auto_apply_for_that_pick() {
        let never = || -> Result<Arc<Statics>, String> { panic!("auto-apply must leave a manual pick alone") };
        // Locked, and the user is faster than the first auto tick.
        let mut auto = Auto::default();
        let locked = in_champ_select(266, 0);
        apply_page(&locked, &sample(), 1, None).unwrap();
        auto.note_manual(&locked);
        let by_hand = locked.writes();
        auto_apply(&locked, &mut auto, &never);
        assert_eq!(locked.writes(), by_hand);

        // Auto applied first, then the user chose by hand: a later unlock
        // and lock of the same pick does not put page 0 back.
        let mut auto = Auto::default();
        let locked = in_champ_select(266, 0);
        auto_apply(&locked, &mut auto, &statics);
        auto.note_manual(&locked);
        let mut hovering = in_champ_select(0, 0);
        hovering.session(json!({"championId": 266}), Some(json!([[pick_action(2, false)]])));
        auto_apply(&hovering, &mut auto, &never);
        let relocked = in_champ_select(266, 0);
        auto_apply(&relocked, &mut auto, &never);
        assert!(relocked.writes().is_empty());
    }

    #[test]
    fn a_manual_apply_does_not_stop_auto_apply_for_another_pick_or_the_next_champ_select() {
        let never = || -> Result<Arc<Statics>, String> { panic!("auto-apply must leave a manual pick alone") };
        let mut auto = Auto::default();
        let other = in_champ_select(1, 0);
        auto.note_manual(&other);
        auto_apply(&other, &mut auto, &never);
        // A different champion later: applied.
        let aatrox = in_champ_select(266, 0);
        auto_apply(&aatrox, &mut auto, &statics);
        assert_eq!(aatrox.writes().len(), 3);

        // Champion select ends: the manual pick is forgotten with it.
        let mut auto = Auto::default();
        let locked = in_champ_select(266, 0);
        auto.note_manual(&locked);
        let mut lobby = in_champ_select(266, 0);
        lobby.gets.remove(CHAMP_SELECT);
        auto_apply(&lobby, &mut auto, &never);
        let next = in_champ_select(266, 0);
        auto_apply(&next, &mut auto, &statics);
        assert_eq!(next.writes().len(), 3);
    }

    #[test]
    fn a_manual_apply_noted_during_a_failed_read_covers_the_next_pick_read() {
        let never = || -> Result<Arc<Statics>, String> { panic!("auto-apply must leave a manual pick alone") };
        let mut auto = Auto::default();
        let mut timeout = in_champ_select(266, 0);
        timeout.no_answer.push(CHAMP_SELECT);
        auto.note_manual(&timeout);
        let locked = in_champ_select(266, 0);
        auto_apply(&locked, &mut auto, &never);
        assert!(locked.writes().is_empty());
    }

    #[test]
    fn a_refused_post_with_free_slots_overwrites_nothing() {
        let mut fake = in_champ_select(266, 0);
        fake.pages(user_pages());
        fake.gets.insert(INVENTORY, (200, r#"{"ownedPageCount":5}"#.to_string()));
        // Even a refusal that says "max" loses to the real slot count.
        fake.post_answer = full();
        assert_eq!(apply_page(&fake, &sample(), 0, None).unwrap_err(), "The client refused the rune page. Max pages reached");
        let writes = fake.writes();
        assert_eq!(writes.len(), 1, "{writes:?}");
        assert!(writes[0].starts_with("POST "));
    }

    #[test]
    fn a_refused_post_overwrites_when_the_inventory_says_every_slot_is_taken() {
        let mut fake = in_champ_select(266, 0);
        fake.pages(user_pages());
        // Two own pages (the preset and the temporary one do not count), two slots.
        fake.gets.insert(INVENTORY, (200, r#"{"ownedPageCount":2}"#.to_string()));
        fake.post_answer = (400, r#"{"message":"Nope"}"#.to_string());
        let sentence = apply_page(&fake, &sample(), 0, None).unwrap();
        assert!(sentence.contains("(replaced \"My page\")"), "{sentence}");
        assert!(fake.writes().iter().any(|c| c.starts_with("PUT /lol-perks/v1/pages/4 ")));
    }

    #[test]
    fn without_an_inventory_only_a_refusal_that_mentions_max_overwrites() {
        let inventories: [Option<(u16, &str)>; 4] = [None, Some((404, "{}")), Some((500, "{}")), Some((200, "{}"))];
        for inventory in inventories {
            let unreadable = |post: &str| {
                let mut fake = in_champ_select(266, 0);
                fake.pages(user_pages());
                match inventory {
                    Some((status, body)) => drop(fake.gets.insert(INVENTORY, (status, body.to_string()))),
                    None => fake.no_answer.push(INVENTORY),
                }
                fake.post_answer = (400, post.to_string());
                fake
            };
            let other = unreadable(r#"{"message":"Not allowed in this phase"}"#);
            assert_eq!(apply_page(&other, &sample(), 0, None).unwrap_err(), "The client refused the rune page. Not allowed in this phase");
            let writes = other.writes();
            assert_eq!(writes.len(), 1, "{writes:?}");
            assert!(writes[0].starts_with("POST "));

            let max = unreadable(r#"{"message":"MAX PAGES REACHED"}"#);
            assert!(apply_page(&max, &sample(), 0, None).unwrap().contains("(replaced \"My page\")"));
        }
    }

    #[test]
    fn apply_refuses_when_the_champion_is_not_the_expected_one() {
        let fake = in_champ_select(266, 0);
        assert_eq!(apply_page(&fake, &sample(), 0, Some("Ahri")).unwrap_err(), "The champion changed. Pick the page again.");
        assert!(fake.writes().is_empty());
        assert!(apply_page(&fake, &sample(), 0, Some("Aatrox")).is_ok());
        assert_eq!(fake.writes().len(), 3);
    }

    #[test]
    fn auto_reports_missing_rune_data_and_does_not_retry_the_same_lock() {
        let mut auto = Auto::default();
        let fake = in_champ_select(266, 0);
        auto_apply(&fake, &mut auto, &|| Err("offline".to_string()));
        assert_eq!(auto.last_message.as_deref(), Some("Rune data is not available: offline"));
        auto_apply(&fake, &mut auto, &|| panic!("the same lock must not load statics again"));
        assert!(fake.writes().is_empty());
    }
}
