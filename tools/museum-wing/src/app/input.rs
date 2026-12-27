//! Controller and keyboard, merged into one set of presses. Up/Down/Left/Right also
//! repeat while held, for scrolling articles and lists.

use gilrs::{Axis, Button, Gilrs};
use macroquad::prelude::*;

pub use museum_wing::nav::{Held, Input};

pub struct Pad {
    gilrs: Option<Gilrs>,
    prev: Held,
    /// When each arrow started being held, for auto-repeat.
    since: [f64; 4],
    last_rep: [f64; 4],
}

const REPEAT_AFTER: f64 = 0.35;
const REPEAT_EVERY: f64 = 0.07;

impl Pad {
    pub fn new() -> Pad {
        Pad { gilrs: Gilrs::new().ok(), prev: Held::default(), since: [0.0; 4], last_rep: [0.0; 4] }
    }

    /// `typing`: a search box is open, so letter keys type instead of walking.
    pub fn read(&mut self, typing: bool, now: f64) -> Input {
        let letters = !typing;
        let k = |c: KeyCode| is_key_down(c);
        let mut h = Held {
            left: k(KeyCode::Left) || (letters && k(KeyCode::A)),
            right: k(KeyCode::Right) || (letters && k(KeyCode::D)),
            up: k(KeyCode::Up) || (letters && k(KeyCode::W)),
            down: k(KeyCode::Down) || (letters && k(KeyCode::S)),
            // While typing, Enter opens the result (Start) instead of typing a key (A).
            a: (letters && k(KeyCode::Enter)) || (letters && k(KeyCode::Space)),
            b: k(KeyCode::Escape) || (letters && k(KeyCode::Backspace)),
            x: letters && (k(KeyCode::LeftShift) || k(KeyCode::RightShift)),
            y: k(KeyCode::Slash) || (letters && k(KeyCode::F)),
            lb: k(KeyCode::PageUp) || (letters && k(KeyCode::Q)),
            rb: k(KeyCode::PageDown) || (letters && k(KeyCode::E)),
            start: k(KeyCode::Tab) || (letters && k(KeyCode::M)) || (typing && k(KeyCode::Enter)),
            stick_x: 0.0,
        };
        if let Some(g) = self.gilrs.as_mut() {
            while g.next_event().is_some() {}
            for (_, gp) in g.gamepads() {
                let sx = gp.value(Axis::LeftStickX);
                let sy = gp.value(Axis::LeftStickY);
                if sx.abs() > h.stick_x.abs() {
                    h.stick_x = sx;
                }
                h.left |= gp.is_pressed(Button::DPadLeft) || sx < -0.5;
                h.right |= gp.is_pressed(Button::DPadRight) || sx > 0.5;
                h.up |= gp.is_pressed(Button::DPadUp) || sy > 0.6;
                h.down |= gp.is_pressed(Button::DPadDown) || sy < -0.6;
                h.a |= gp.is_pressed(Button::South);
                h.b |= gp.is_pressed(Button::East);
                h.x |= gp.is_pressed(Button::West) || gp.is_pressed(Button::LeftTrigger2) || gp.is_pressed(Button::RightTrigger2);
                h.y |= gp.is_pressed(Button::North);
                h.lb |= gp.is_pressed(Button::LeftTrigger);
                h.rb |= gp.is_pressed(Button::RightTrigger);
                h.start |= gp.is_pressed(Button::Start) || gp.is_pressed(Button::Select);
            }
        }
        let p = self.prev;
        self.prev = h;
        let mut arrow = |i: usize, now_held: bool, was: bool| -> bool {
            if now_held && !was {
                self.since[i] = now;
                self.last_rep[i] = now;
                return true;
            }
            if now_held && now - self.since[i] > REPEAT_AFTER && now - self.last_rep[i] > REPEAT_EVERY {
                self.last_rep[i] = now;
                return true;
            }
            false
        };
        let (up, down, left, right) = (arrow(0, h.up, p.up), arrow(1, h.down, p.down), arrow(2, h.left, p.left), arrow(3, h.right, p.right));
        let mut typed = Vec::new();
        let mut backspace = false;
        if typing {
            while let Some(c) = get_char_pressed() {
                if c.is_ascii_alphanumeric() || c == ' ' || c == '-' || c == '\'' {
                    typed.push(c);
                }
            }
            backspace = is_key_pressed(KeyCode::Backspace);
        } else {
            while get_char_pressed().is_some() {}
        }
        Input {
            held: h,
            up,
            down,
            left,
            right,
            a: h.a && !p.a,
            b: h.b && !p.b,

            y: h.y && !p.y,
            lb: h.lb && !p.lb,
            rb: h.rb && !p.rb,
            start: h.start && !p.start,
            typed,
            backspace,
        }
    }
}
