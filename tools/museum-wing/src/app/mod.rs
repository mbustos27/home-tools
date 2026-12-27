//! The museum's state and what each button does. Drawing lives in `world` and `ui`.

pub mod gfx;
pub mod input;
pub mod ui;
pub mod world;

use macroquad::prelude::get_time;
use museum_wing::catalog;
use museum_wing::covers::{Loader, SMALL};
use museum_wing::exhibits::{Item, Wing};
use museum_wing::launch::{self, Plan, Press};
use museum_wing::layout::{self, Spot, WingLayout, ROWS, SCREEN_H, SCREEN_W};
use museum_wing::library::{Access, Library};
pub use museum_wing::nav::{FindStep, FindView, Focus, Input, Overlay, ReaderView, Search, KEYS, MAX_HITS, READER_LINES};
use museum_wing::nights::Night;
use museum_wing::tonight::{self, Tonight};
use museum_wing::reader::{self, Request};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const WALK: f32 = 80.0;
/// Left edge of the Tonight board in the lobby.
pub const BOARD_X: f32 = 296.0;

/// What the Tonight board is built from, kept so it can be rebuilt when the handheld list changes.
pub struct TonightSrc {
    pub state: String,
    pub config: String,
    pub nights: Vec<Night>,
    pub up_next: Vec<tonight::UpNext>,
    pub up_next_file: PathBuf,
}

impl TonightSrc {
    pub fn build(&self, wings: &[Wing]) -> Tonight {
        tonight::build(&self.state, &self.config, &self.nights, wings, &self.up_next, 6)
    }
}
pub const RUN: f32 = 280.0;

pub struct Petal {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub phase: f32,
}

pub struct Museum {
    pub wings: Vec<Wing>,
    pub lay: Vec<WingLayout>,
    pub world_w: f32,
    pub x: f32,
    pub facing_right: bool,
    pub walk_t: f32,
    pub walking: bool,
    pub row: usize,
    pub overlay: Overlay,
    pub covers: HashMap<(usize, usize), (macroquad::texture::Texture2D, macroquad::texture::Texture2D)>,
    pub failed: HashSet<(usize, usize)>,
    pub requested: HashSet<(usize, usize)>,
    pub petals: Vec<Petal>,
    pub toast: Option<(String, f64)>,
    pub pc_home: Option<PathBuf>,
    pub switch_cmds: Vec<String>,
    pub allow_launch: bool,
    pub fade: f32,
    pub library: Library,
    pub wikipedia: Option<PathBuf>,
    pub quit: bool,
    pub tonight: Tonight,
    tonight_src: TonightSrc,
    /// Every item title, wing by wing, for searching.
    pub titles: Vec<Vec<String>>,
    card_plan: Option<((usize, usize), Plan)>,
}

fn rnd(seed: &mut u32) -> f32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    (*seed % 10_000) as f32 / 10_000.0
}

impl Museum {
    pub fn new(wings: Vec<Wing>, pc_home: Option<PathBuf>, library: Library, allow_launch: bool, tonight_src: TonightSrc) -> Museum {
        let titles = wings.iter().map(|w| w.items.iter().map(|i| i.title().to_string()).collect()).collect();
        let tonight = tonight_src.build(&wings);
        let lay = layout::layout(&wings.iter().map(|w| w.items.len()).collect::<Vec<_>>());
        let world_w = layout::world_width(&lay);
        let switch_cmds = pc_home.as_ref().and_then(|h| catalog::read_custom_systems(h).commands.get("switch").cloned()).unwrap_or_default();
        let mut seed = 0x9e37_79b9u32;
        let petals = (0..26).map(|_| Petal { x: rnd(&mut seed) * SCREEN_W, y: rnd(&mut seed) * SCREEN_H, vx: -4.0 + rnd(&mut seed) * 8.0, vy: 6.0 + rnd(&mut seed) * 8.0, phase: rnd(&mut seed) * 6.0 }).collect();
        let wikipedia = museum_wing::library::wikipedia(&library);
        Museum {
            wings,
            lay,
            world_w,
            x: 120.0,
            facing_right: true,
            walk_t: 0.0,
            walking: false,
            row: 0,
            overlay: Overlay::None,
            covers: HashMap::new(),
            failed: HashSet::new(),
            requested: HashSet::new(),
            petals,
            toast: None,
            pc_home,
            switch_cmds,
            allow_launch,
            fade: 0.0,
            library,
            wikipedia,
            quit: false,
            tonight,
            tonight_src,
            titles,
            card_plan: None,
        }
    }

    pub fn spot(&self) -> Spot {
        layout::spot_at(&self.lay, self.x)
    }

    pub fn jump_to_wing(&mut self, i: usize) {
        if let Some(w) = self.lay.get(i) {
            self.x = w.pedestal_x + layout::PEDESTAL_W / 2.0;
            self.facing_right = true;
            self.fade = 1.0;
        }
    }

    pub fn jump_to_item(&mut self, wing: usize, item: usize) {
        let (c, r) = self.lay[wing].slot_of(item);
        self.x = self.lay[wing].column_center(c);
        self.row = r;
        self.facing_right = true;
        self.fade = 1.0;
    }

    /// The first letters of a wing's items, for the map's letter jump.
    pub fn letters(&self, wing: usize) -> Vec<char> {
        museum_wing::nav::letters(&self.titles[wing], self.wings[wing].front)
    }

    pub fn plan_for(&mut self, wing: usize, item: usize) -> Plan {
        if let Some((key, plan)) = &self.card_plan
            && *key == (wing, item)
        {
            return plan.clone();
        }
        let plan = match &self.wings[wing].items[item] {
            Item::Game(g) => {
                let sys_dir = self.pc_home.as_ref().map(|h| catalog::system_dir(h, &g.system));
                launch::plan(g, &self.switch_cmds, sys_dir.as_deref(), &launch::RealDisk)
            }
            _ => Plan::No(String::new()),
        };
        self.card_plan = Some(((wing, item), plan.clone()));
        plan
    }

    pub fn can_read_about(&self, item: &Item) -> bool {
        self.wikipedia.is_some() && item.topic().is_some()
    }

    fn open_reader(&mut self, book: PathBuf, name: String, req: Request, worker: &reader::Worker) {
        let back = std::mem::replace(&mut self.overlay, Overlay::None);
        let mut view = ReaderView::new(book, name, back);
        view.ask(req, &mut |id, r| worker.send(id, r));
        self.overlay = Overlay::Reader(Box::new(view));
    }

    pub fn read_topic(&mut self, topic: String, worker: &reader::Worker) {
        if let Some(wp) = self.wikipedia.clone() {
            self.open_reader(wp.clone(), "Wikipedia".into(), Request::Open { book: wp, path: None, topic: Some(topic) }, worker);
        }
    }

    pub fn read_path(&mut self, path: String, worker: &reader::Worker) {
        if let Some(wp) = self.wikipedia.clone() {
            self.open_reader(wp.clone(), "Wikipedia".into(), Request::Open { book: wp, path: Some(path), topic: None }, worker);
        }
    }

    pub fn update(&mut self, inp: &Input, dt: f32, worker: &reader::Worker) {
        self.fade = (self.fade - dt * 2.5).max(0.0);
        if let Some((_, t)) = &self.toast
            && get_time() > *t
        {
            self.toast = None;
        }
        if !matches!(self.overlay, Overlay::Card { .. }) {
            self.card_plan = None;
        }
        self.receive_reader(worker);
        match self.overlay.clone() {
            Overlay::None => self.update_walk(inp, dt),
            Overlay::Map { sel, letter } => self.update_map(inp, sel, letter),
            Overlay::WingCard { wing } => {
                if inp.b || inp.a {
                    self.overlay = Overlay::None;
                } else if inp.y
                    && let Some(p) = self.wings[wing].wiki.clone() {
                        self.read_path(p, worker);
                    }
            }
            Overlay::Card { wing, item, scroll, confirm, msg } => self.update_card(inp, wing, item, scroll, confirm, msg, worker),
            Overlay::Reader(_) => self.update_reader(inp, worker),
            Overlay::Find(_) => self.update_find(inp, worker),
            Overlay::Tonight { sel } => self.update_tonight(inp, sel),
        }
    }

    fn update_find(&mut self, inp: &Input, worker: &reader::Worker) {
        let Overlay::Find(view) = &mut self.overlay else { return };
        match view.input(inp, &self.titles) {
            FindStep::Stay => {}
            FindStep::Close => self.overlay = Overlay::None,
            FindStep::Open(w, i) => {
                self.jump_to_item(w, i);
                self.overlay = Overlay::Card { wing: w, item: i, scroll: 0, confirm: false, msg: None };
            }
            FindStep::ReadWiki(q) => {
                self.overlay = Overlay::None;
                self.read_topic(q, worker);
            }
        }
    }

    fn update_tonight(&mut self, inp: &Input, sel: usize) {
        let n = self.tonight.entries.len();
        if inp.b || inp.start {
            self.overlay = Overlay::None;
        } else if n > 0 && inp.down {
            self.overlay = Overlay::Tonight { sel: (sel + 1).min(n - 1) };
        } else if inp.up {
            self.overlay = Overlay::Tonight { sel: sel.saturating_sub(1) };
        } else if inp.a
            && let Some(e) = self.tonight.entries.get(sel)
            && let Some((w, i)) = e.target
        {
            self.jump_to_item(w, i);
            self.overlay = Overlay::Card { wing: w, item: i, scroll: 0, confirm: false, msg: None };
        }
    }

    /// Adds or removes a handheld game from "up next on the handheld" and refreshes the board.
    fn toggle_up_next(&mut self, system: &str, title: &str) -> String {
        match tonight::toggle_up_next(&self.tonight_src.up_next_file, system, title) {
            Ok(on) => {
                self.tonight_src.up_next = tonight::load_up_next(&self.tonight_src.up_next_file);
                self.tonight = self.tonight_src.build(&self.wings);
                if on { "Added to up next on the handheld.".into() } else { "Taken off the handheld list.".into() }
            }
            Err(e) => format!("Could not save the handheld list: {e}"),
        }
    }

    pub fn on_up_next(&self, system: &str, title: &str) -> bool {
        tonight::is_up_next(&self.tonight_src.up_next, system, title)
    }

    fn update_map(&mut self, inp: &Input, sel: usize, letter: Option<char>) {
        // One row per wing, then "Leave the museum".
        let n = self.wings.len() + 1;
        if inp.b || inp.start {
            self.overlay = Overlay::None;
        } else if inp.down {
            self.overlay = Overlay::Map { sel: (sel + 1) % n, letter: None };
        } else if inp.up {
            self.overlay = Overlay::Map { sel: (sel + n - 1) % n, letter: None };
        } else if (inp.right || inp.left) && sel < self.wings.len() {
            let letters = self.letters(sel);
            if !letters.is_empty() {
                let pos = letter.and_then(|l| letters.iter().position(|c| *c == l));
                let next = match (pos, inp.right) {
                    (None, true) => Some(0),
                    (None, false) => Some(letters.len() - 1),
                    (Some(p), true) if p + 1 < letters.len() => Some(p + 1),
                    (Some(p), false) if p > 0 => Some(p - 1),
                    _ => None,
                };
                self.overlay = Overlay::Map { sel, letter: next.map(|i| letters[i]) };
            }
        } else if inp.a {
            self.overlay = Overlay::None;
            if sel == self.wings.len() {
                self.quit = true;
                return;
            }
            match letter {
                Some(l) => {
                    // The front row is not alphabetical; letters start after it.
                    let front = self.wings[sel].front;
                    let first = self.wings[sel].items.iter().enumerate().skip(front).find(|(_, it)| {
                        let c = it.title().chars().find(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).unwrap_or('#');
                        (if c.is_ascii_digit() { '#' } else { c }) == l
                    }).map(|(i, _)| i);
                    match first {
                        Some(i) => self.jump_to_item(sel, i),
                        None => self.jump_to_wing(sel),
                    }
                }
                None => self.jump_to_wing(sel),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn update_card(&mut self, inp: &Input, wing: usize, item: usize, scroll: usize, confirm: bool, msg: Option<String>, worker: &reader::Worker) {
        if inp.b {
            self.overlay = if confirm { Overlay::Card { wing, item, scroll, confirm: false, msg: None } } else { Overlay::None };
            return;
        }
        let lines = museum_wing::font::wrap(&self.wings[wing].items[item].body(), ui::CARD_TEXT_W).len();
        if inp.down && scroll + ui::CARD_LINES < lines {
            self.overlay = Overlay::Card { wing, item, scroll: scroll + 1, confirm, msg: msg.clone() };
        }
        if inp.up && scroll > 0 {
            self.overlay = Overlay::Card { wing, item, scroll: scroll - 1, confirm, msg: msg.clone() };
        }
        if inp.right || inp.left {
            let n = self.wings[wing].items.len();
            let next = if inp.right { (item + 1) % n } else { (item + n - 1) % n };
            let (c, r) = self.lay[wing].slot_of(next);
            self.x = self.lay[wing].column_center(c);
            self.row = r;
            self.overlay = Overlay::Card { wing, item: next, scroll: 0, confirm: false, msg: None };
            // Moving to another item cancels any confirm; A is ignored this frame.
            return;
        }
        let it = self.wings[wing].items[item].clone();
        if inp.y && self.can_read_about(&it) {
            if let Some(t) = it.topic() {
                self.read_topic(t, worker);
            }
            return;
        }
        if !inp.a {
            return;
        }
        match &it {
            // A game only on the handheld: A puts it on (or takes it off) the up-next list.
            Item::Game(g) if !g.on_pc && g.on_handheld => {
                let msg = self.toggle_up_next(&g.system, &g.name);
                self.overlay = Overlay::Card { wing, item, scroll, confirm: false, msg: Some(msg) };
            }
            Item::Game(_) => {
                let plan = self.plan_for(wing, item);
                match launch::press_a(&plan, confirm) {
                    Press::Explain => self.overlay = Overlay::Card { wing, item, scroll, confirm: false, msg: Some(plan.describe()) },
                    Press::Ask => self.overlay = Overlay::Card { wing, item, scroll, confirm: true, msg: Some(plan.describe()) },
                    Press::Start => {
                        let res = if self.allow_launch { launch::run(&plan) } else { Err("Starting games is off in picture mode.".into()) };
                        let text = match res {
                            Ok(()) => format!("Starting {}...", it.title()),
                            Err(e) => e,
                        };
                        self.overlay = Overlay::Card { wing, item, scroll, confirm: false, msg: Some(text) };
                    }
                }
            }
            Item::Book(b) => {
                if self.library.access == Access::Open && b.is_zim() {
                    let file = b.file(&self.library.root);
                    self.open_reader(file.clone(), b.name.clone(), Request::Open { book: file, path: None, topic: None }, worker);
                } else {
                    let why = if b.is_zim() { "The library folder cannot be read. Connect or unlock its drive to read this book." } else { "This is software, not a book. It stays on the shelf." };
                    self.overlay = Overlay::Card { wing, item, scroll, confirm: false, msg: Some(why.into()) };
                }
            }
            _ => {}
        }
    }

    fn receive_reader(&mut self, worker: &reader::Worker) {
        while let Ok((id, ans)) = worker.rx.try_recv() {
            // Answers for a reader that is no longer open are simply dropped.
            if let Overlay::Reader(view) = &mut self.overlay {
                view.receive(id, ans);
            }
        }
    }

    fn update_reader(&mut self, inp: &Input, worker: &reader::Worker) {
        let now = get_time();
        let Overlay::Reader(view) = &mut self.overlay else { return };
        if view.input(inp, now, &mut |id, r| worker.send(id, r)) {
            let back = std::mem::replace(&mut view.back_to, Box::new(Overlay::None));
            self.overlay = *back;
        }
    }

    fn update_walk(&mut self, inp: &Input, dt: f32) {
        let h = inp.held;
        let mut dir = 0.0;
        if h.left {
            dir -= 1.0;
        }
        if h.right {
            dir += 1.0;
        }
        if dir == 0.0 && h.stick_x.abs() > 0.2 {
            dir = h.stick_x;
        }
        let speed = if h.x { RUN } else { WALK };
        self.walking = dir != 0.0;
        if self.walking {
            self.facing_right = dir > 0.0;
            self.x = (self.x + dir * speed * dt).clamp(16.0, self.world_w - 16.0);
            self.walk_t += dt * if h.x { 2.4 } else { 1.0 };
        } else {
            self.walk_t = 0.0;
        }
        if inp.start {
            let sel = layout::wing_index(&self.lay, self.x).unwrap_or(0);
            self.overlay = Overlay::Map { sel, letter: None };
            return;
        }
        if inp.y {
            self.overlay = Overlay::Find(Box::new(FindView::new(self.wikipedia.is_some())));
            return;
        }
        let here = layout::wing_index(&self.lay, self.x);
        if inp.rb {
            let next = match here {
                Some(i) => i + 1,
                None if self.x < layout::LOBBY_W => 0,
                None => self.lay.iter().position(|w| w.start > self.x).unwrap_or(self.lay.len()),
            };
            if next < self.lay.len() {
                self.jump_to_wing(next);
            }
        }
        if inp.lb {
            match here {
                Some(i) if self.x > self.lay[i].pedestal_x + layout::PEDESTAL_W => self.jump_to_wing(i),
                Some(i) if i > 0 => self.jump_to_wing(i - 1),
                _ => {
                    self.x = 120.0;
                    self.fade = 1.0;
                }
            }
        }
        match self.spot() {
            Spot::Column(w, c) => {
                let max_row = (0..ROWS).rev().find(|r| self.lay[w].game_at(c, *r).is_some()).unwrap_or(0);
                if inp.up && self.row > 0 {
                    self.row -= 1;
                }
                if inp.down && self.row < max_row {
                    self.row += 1;
                }
                self.row = self.row.min(max_row);
                if inp.a
                    && let Some(g) = self.lay[w].game_at(c, self.row)
                {
                    self.overlay = Overlay::Card { wing: w, item: g, scroll: 0, confirm: false, msg: None };
                }
            }
            Spot::Console(w) | Spot::Plaque(w) | Spot::Arch(w) => {
                if inp.a {
                    self.overlay = Overlay::WingCard { wing: w };
                }
            }
            Spot::Lobby => {
                if inp.a {
                    self.overlay = if self.at_board() { Overlay::Tonight { sel: 0 } } else { Overlay::Map { sel: 0, letter: None } };
                }
            }
            Spot::Hall => {}
        }
    }

    /// Standing at the Tonight board in the lobby.
    pub fn at_board(&self) -> bool {
        self.spot() == Spot::Lobby && self.x >= BOARD_X - 10.0
    }

    /// Asks the loader for pictures near the curator (and for an open card).
    pub fn request_covers(&mut self, loader: &Loader, cam: f32) {
        let lo = cam - SCREEN_W;
        let hi = cam + SCREEN_W * 2.0;
        let mut want: Vec<(usize, usize)> = Vec::new();
        if let Overlay::Card { wing, item, .. } = self.overlay {
            want.push((wing, item));
        }
        for (wi, w) in self.lay.iter().enumerate() {
            if w.end < lo || w.frames_x > hi {
                continue;
            }
            let c0 = (((lo - w.frames_x) / layout::COL_STEP).floor().max(0.0)) as usize;
            let c1 = (((hi - w.frames_x) / layout::COL_STEP).ceil().max(0.0) as usize).min(w.columns);
            for c in c0..c1 {
                for r in 0..ROWS {
                    if let Some(g) = w.game_at(c, r) {
                        want.push((wi, g));
                    }
                }
            }
        }
        for key in want {
            if !self.requested.insert(key) {
                continue;
            }
            match self.wings[key.0].items[key.1].art() {
                Some(p) => loader.request(key, p.clone()),
                None => {
                    self.failed.insert(key);
                }
            }
        }
    }

    pub fn receive_covers(&mut self, loader: &Loader) {
        for _ in 0..24 {
            let Ok(done) = loader.rx.try_recv() else { break };
            match (done.small, done.big) {
                (Some(s), Some(b)) if s.w == SMALL.0 => {
                    self.covers.insert(done.key, (gfx::tex(&s), gfx::tex(&b)));
                }
                _ => {
                    self.failed.insert(done.key);
                }
            }
        }
    }

    pub fn pending(&self) -> usize {
        self.requested.len().saturating_sub(self.covers.len() + self.failed.len())
    }

    pub fn reader_busy(&self) -> bool {
        matches!(&self.overlay, Overlay::Reader(v) if v.loading())
    }
}

/// Where the curator was standing last time (a wing id and an x inside it).
pub fn state_path() -> PathBuf {
    museum_wing::plaques::cache_path().with_file_name("where.txt")
}

pub fn load_position(m: &mut Museum, path: &Path) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    let mut parts = text.split_whitespace();
    let (Some(id), Some(dx)) = (parts.next(), parts.next().and_then(|v| v.parse::<f32>().ok())) else { return };
    if let Some(i) = m.wings.iter().position(|w| w.id == id) {
        let w = &m.lay[i];
        m.x = (w.start + dx).clamp(w.start, w.end - 1.0);
    }
}

pub fn save_position(m: &Museum, path: &Path) {
    if let Some(i) = layout::wing_index(&m.lay, m.x) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, format!("{} {}", m.wings[i].id, (m.x - m.lay[i].start).round()));
    }
}
