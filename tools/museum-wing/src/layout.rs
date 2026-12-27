//! Where everything stands in the gallery. The museum is one long hall seen from the
//! side, measured in native pixels (the screen is 480 x 270). Each wing is:
//!
//!   [arch] [pedestal] [plaque] [frame columns ...] [gap]
//!
//! Frames hang in `ROWS` rows. Pure maths, no drawing, so it can be tested.

pub const SCREEN_W: f32 = 480.0;
pub const SCREEN_H: f32 = 270.0;
/// Where the curator's feet are.
pub const FLOOR_Y: f32 = 222.0;
pub const ROWS: usize = 3;
pub const FRAME_W: f32 = 30.0;
pub const FRAME_H: f32 = 40.0;
pub const COL_STEP: f32 = 40.0;
/// Top of each frame row.
pub const ROW_Y: [f32; ROWS] = [40.0, 82.0, 124.0];

pub const ARCH_W: f32 = 96.0;
pub const PEDESTAL_W: f32 = 120.0;
pub const PLAQUE_W: f32 = 190.0;
pub const WING_GAP: f32 = 64.0;
/// The lobby: the title, the entrance ofrenda and the Tonight board.
pub const LOBBY_W: f32 = 440.0;

#[derive(Clone, Debug, PartialEq)]
pub struct WingLayout {
    pub start: f32,
    pub arch_x: f32,
    pub pedestal_x: f32,
    pub plaque_x: f32,
    pub frames_x: f32,
    pub columns: usize,
    pub end: f32,
    pub games: usize,
}

impl WingLayout {
    /// Centre x of a frame column.
    pub fn column_center(&self, col: usize) -> f32 {
        self.frames_x + col as f32 * COL_STEP + COL_STEP / 2.0
    }

    /// Game index for a column and row, if a frame hangs there.
    /// Games fill each column top to bottom, then move right.
    pub fn game_at(&self, col: usize, row: usize) -> Option<usize> {
        if col >= self.columns || row >= ROWS {
            return None;
        }
        let i = col * ROWS + row;
        (i < self.games).then_some(i)
    }

    pub fn slot_of(&self, game: usize) -> (usize, usize) {
        (game / ROWS, game % ROWS)
    }

    pub fn frame_pos(&self, game: usize) -> (f32, f32) {
        let (c, r) = self.slot_of(game);
        (self.column_center(c) - FRAME_W / 2.0, ROW_Y[r])
    }
}

/// Lays the wings out left to right after the lobby.
pub fn layout(game_counts: &[usize]) -> Vec<WingLayout> {
    let mut x = LOBBY_W;
    game_counts
        .iter()
        .map(|&games| {
            let columns = games.div_ceil(ROWS);
            let start = x;
            let arch_x = start;
            let pedestal_x = arch_x + ARCH_W;
            let plaque_x = pedestal_x + PEDESTAL_W;
            let frames_x = plaque_x + PLAQUE_W;
            let end = frames_x + columns as f32 * COL_STEP + WING_GAP;
            x = end;
            WingLayout { start, arch_x, pedestal_x, plaque_x, frames_x, columns, end, games }
        })
        .collect()
}

pub fn world_width(wings: &[WingLayout]) -> f32 {
    wings.last().map(|w| w.end).unwrap_or(LOBBY_W) + 200.0
}

/// What the curator is standing in front of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Lobby,
    Arch(usize),
    Console(usize),
    Plaque(usize),
    /// Wing, column.
    Column(usize, usize),
    Hall,
}

pub fn spot_at(wings: &[WingLayout], x: f32) -> Spot {
    if x < LOBBY_W {
        return Spot::Lobby;
    }
    for (i, w) in wings.iter().enumerate() {
        if x < w.start || x >= w.end {
            continue;
        }
        if x < w.pedestal_x {
            return Spot::Arch(i);
        }
        if x < w.plaque_x {
            return Spot::Console(i);
        }
        if x < w.frames_x {
            return Spot::Plaque(i);
        }
        let col = ((x - w.frames_x) / COL_STEP).floor() as usize;
        if col < w.columns {
            return Spot::Column(i, col);
        }
        return Spot::Hall;
    }
    Spot::Hall
}

/// Which wing a world x belongs to (the lobby counts as before the first wing).
pub fn wing_index(wings: &[WingLayout], x: f32) -> Option<usize> {
    wings.iter().position(|w| x >= w.start && x < w.end)
}

/// Camera left edge that keeps the curator a little left of centre, clamped to the hall.
pub fn camera_x(player_x: f32, world_w: f32) -> f32 {
    (player_x - SCREEN_W * 0.42).clamp(0.0, (world_w - SCREEN_W).max(0.0)).round()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wings_follow_each_other_without_overlap() {
        let w = layout(&[7, 538, 1]);
        assert_eq!(w[0].start, LOBBY_W);
        assert_eq!(w[1].start, w[0].end);
        assert_eq!(w[2].start, w[1].end);
        assert_eq!(w[1].columns, 180);
        assert_eq!(w[2].columns, 1);
        assert!(world_width(&w) > w[2].end);
    }

    #[test]
    fn every_game_has_exactly_one_frame() {
        for n in [1usize, 2, 3, 4, 55, 538] {
            let w = &layout(&[n])[0];
            let mut seen = vec![false; n];
            for c in 0..w.columns {
                for r in 0..ROWS {
                    if let Some(i) = w.game_at(c, r) {
                        assert!(!seen[i]);
                        seen[i] = true;
                        assert_eq!(w.slot_of(i), (c, r));
                    }
                }
            }
            assert!(seen.iter().all(|s| *s), "{n} games");
            assert_eq!(w.game_at(w.columns, 0), None);
            assert_eq!(w.game_at(0, ROWS), None);
        }
    }

    #[test]
    fn spots_along_a_wing() {
        let ws = layout(&[5]);
        let w = &ws[0];
        assert_eq!(spot_at(&ws, 10.0), Spot::Lobby);
        assert_eq!(spot_at(&ws, w.arch_x + 1.0), Spot::Arch(0));
        assert_eq!(spot_at(&ws, w.pedestal_x + 1.0), Spot::Console(0));
        assert_eq!(spot_at(&ws, w.plaque_x + 1.0), Spot::Plaque(0));
        assert_eq!(spot_at(&ws, w.column_center(1)), Spot::Column(0, 1));
        assert_eq!(spot_at(&ws, w.end - 1.0), Spot::Hall);
        assert_eq!(spot_at(&ws, w.end + 50.0), Spot::Hall);
        assert_eq!(wing_index(&ws, w.column_center(0)), Some(0));
        assert_eq!(wing_index(&ws, 5.0), None);
    }

    #[test]
    fn camera_stays_inside_the_hall() {
        assert_eq!(camera_x(0.0, 5000.0), 0.0);
        assert_eq!(camera_x(4990.0, 5000.0), 5000.0 - SCREEN_W);
        assert_eq!(camera_x(100.0, 200.0), 0.0, "hall narrower than the screen");
    }

    // Checked at compile time: the curator must not cover the bottom row of frames,
    // and frames must not touch each other.
    const _: () = assert!(ROW_Y[ROWS - 1] + FRAME_H < FLOOR_Y - 30.0);
    const _: () = assert!(COL_STEP > FRAME_W);
}
