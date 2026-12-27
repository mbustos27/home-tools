//! The curator: a Dia de los Muertos catrin in a top hat with marigolds, a sugar-skull
//! face, cravat, vest with a watch chain, tailcoat and a cane. The head, hat and coat are
//! hand-drawn rows; legs and cane are drawn per frame so the walk can swing.

use crate::art::{BONE, BONE_SHADE, GOLD, GOLD_DARK, GOLD_LIGHT, INK, MAGENTA, MARIGOLD, MARIGOLD_DARK, TEAL};
use crate::pixel::{Canvas, Rgba};

pub const W: usize = 34;
pub const H: usize = 65;
/// The row the soles stand on.
const GROUND: i32 = 64;

#[rustfmt::skip]
const HAT: [&str; 15] = [
    "...........KKKKKKKKKK.............",
    "...........KhHHHHHHHK.............",
    "...........KhHHHHHHHK.............",
    "...........KhHHHHHHHK.............",
    "...........KhHHHHHHHK.............",
    "...........KhHHHHHHHK.............",
    ".........oOKhHHHHHHHK.............",
    "........oOYORRRRRRRRK.............",
    ".......PoOOORRGGRRRRK.............",
    "........PoOKRRRRRRRRK.............",
    ".........g.KhHHHHHHHK.............",
    ".........g.KhHHHHHHHK.............",
    "......KKKKKKKKKKKKKKKKKKKK........",
    ".....KhHHHHHHHHHHHHHHHHHHHK.......",
    "......KKKKKKKKKKKKKKKKKKKK........",
];

#[rustfmt::skip]
const FACE: [&str; 18] = [
    "..........KKKKKKKKKKKK............",
    ".........KWWWWWPPWWWWWK...........",
    "........KwWWWWPTTPWWWWWK..........",
    "........KwWWWWWPPWWWWWWK..........",
    "........KwWWWWWWWWWWWWWK..........",
    "........KwWWWOWOWWWOWOWK..........",
    "........KwWWOEEEOWOEEEOK..........",
    "........KwWWOEQEOWOEQEOK..........",
    "........KwWWOEEEOWOEEEOK..........",
    "........KwWWWOWOWWWOWOWK..........",
    "........KwwWWWWWWKKWWWWK..........",
    "........KwwWPWWWWWKWWWWK..........",
    ".........KwPWPWWWWWWWWK...........",
    ".........KwwWKKKKKKKKWK...........",
    ".........KwwWKWKWKWKWWK...........",
    "..........KwwWWWWWWWWK............",
    "...........KKwwwwwwKK.............",
    ".............KKKKKK...............",
];

#[rustfmt::skip]
const COAT: [&str; 17] = [
    "...........KVVVVBBBBVVK...........",
    "..........KSVVVBBBBBBVSK..........",
    ".........KSSVVVVBBVVVVSSK.........",
    "........KSSSsVVVVGVVVVsSSK........",
    "........KSSsSSVVVVVVVVSOSSK.......",
    "........KSSsSSSVVGVVVSSSsSSK......",
    "........KSSsSSSSVVVVSSSSsSSK......",
    "........KSSsSSSSGVGVSSSSsSSK......",
    "........KSSsSSSSSGGSSSSSKsSK......",
    "........KSSsSSSSSSSSSSSKWWWK......",
    "........KSSsSSSSSSSSSSSKWWWWK.....",
    "........KSSSKSSSSSSSSSSKKKKK......",
    ".......KSSSK.KLLLLLLLLK...........",
    ".......KSSSK.KLLLLLLLLK...........",
    ".......KSSK..KLLLLLLLLK...........",
    ".......KSSK..KLLLKLLLLK...........",
    "........KK........................",
];

#[rustfmt::skip]
const COAT_TIP: [&str; 17] = [
    "...........KVVVVBBBBVVK...........",
    "..........KSVVVBBBBBBVSK..........",
    ".........KSSVVVVBBVVVVSSK.........",
    "........KSSSsVVVVGVVVVsSSK........",
    "........KSSsSSVVVVVVVVSOSSK.......",
    "........KSSsSSSVVGVVVSSSsSSK......",
    "........KSSsSSSSVVVVSSSSsSSK......",
    "........KSSsSSSSGVGVSSSSsSSK......",
    "........KSSsSSSSSGGSSSSSKsSK......",
    "........KSSsSSSSSSSSSSSKsSK.......",
    "........KSSsSSSSSSSSSSSKSK........",
    "........KSSSKSSSSSSSSSSKK.........",
    ".......KSSSK.KLLLLLLLLK...........",
    ".......KSSSK.KLLLLLLLLK...........",
    ".......KSSK..KLLLLLLLLK...........",
    ".......KSSK..KLLLKLLLLK...........",
    "........KK........................",
];

fn palette() -> Vec<(char, Rgba)> {
    vec![
        ('K', INK),
        ('H', Rgba::rgb(36, 30, 46)),
        ('h', Rgba::rgb(88, 78, 110)),
        ('R', Rgba::rgb(196, 36, 64)),
        ('G', GOLD),
        ('O', MARIGOLD),
        ('o', MARIGOLD_DARK),
        ('Y', Rgba::rgb(255, 224, 80)),
        ('P', MAGENTA),
        ('T', TEAL),
        ('g', Rgba::rgb(70, 140, 60)),
        ('W', BONE),
        ('w', BONE_SHADE),
        ('E', Rgba::rgb(30, 18, 36)),
        ('Q', Rgba::rgb(255, 255, 255)),
        ('V', Rgba::rgb(250, 240, 214)),
        ('B', Rgba::rgb(190, 30, 70)),
        ('S', Rgba::rgb(42, 32, 66)),
        ('s', Rgba::rgb(84, 68, 120)),
        ('L', Rgba::rgb(50, 42, 70)),
    ]
}

const LEG: Rgba = Rgba::rgb(50, 42, 70);
const LEG_BACK: Rgba = Rgba::rgb(32, 26, 46);
const SHOE: Rgba = Rgba::rgb(18, 12, 20);
const CANE: Rgba = Rgba::rgb(110, 62, 36);

/// A leg from the hip to a foot, 4 px wide with a dark outline, plus a shoe pointing right.
fn leg(c: &mut Canvas, hip_x: i32, hip_y: i32, foot_x: i32, lift: i32, col: Rgba) {
    let foot_y = GROUND - 2 - lift;
    let steps = (foot_y - hip_y).max(1);
    for pass in 0..2 {
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let x = hip_x as f32 + (foot_x - hip_x) as f32 * t;
            let y = hip_y + i;
            if pass == 0 {
                c.rect(x.round() as i32 - 1, y, 6, 1, INK);
            } else {
                c.rect(x.round() as i32, y, 4, 1, col);
            }
        }
    }
    // Shoe: toe to the right, a shine on top.
    c.rect(foot_x - 1, foot_y, 8, 3, INK);
    c.rect(foot_x, foot_y, 6, 2, SHOE);
    c.set(foot_x + 4, foot_y, Rgba::rgb(110, 100, 130));
}

/// The cane from the hand down to the floor, with a gold knob.
fn cane(c: &mut Canvas, hand_x: i32, hand_y: i32, tip_x: i32) {
    let steps = GROUND - hand_y;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = (hand_x as f32 + (tip_x - hand_x) as f32 * t).round() as i32;
        c.set(x, hand_y + i, CANE);
    }
    c.rect(hand_x - 1, hand_y - 2, 3, 2, GOLD);
    c.set(hand_x - 1, hand_y - 2, GOLD_LIGHT);
    c.set(tip_x, GROUND, GOLD_DARK);
}

#[derive(Clone, Copy)]
struct Pose {
    back_foot: i32,
    back_lift: i32,
    front_foot: i32,
    front_lift: i32,
    bob: i32,
    cane_tip: i32,
}

/// One sleeve segment, 3 px wide with a dark outline, between two points.
fn sleeve(c: &mut Canvas, a: (i32, i32), b: (i32, i32), pass: u8) {
    let steps = (a.0 - b.0).abs().max((a.1 - b.1).abs()).max(1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = (a.0 as f32 + (b.0 - a.0) as f32 * t).round() as i32;
        let y = (a.1 as f32 + (b.1 - a.1) as f32 * t).round() as i32;
        if pass == 0 {
            c.rect(x - 1, y - 1, 5, 5, INK);
        } else {
            c.rect(x, y, 3, 3, Rgba::rgb(42, 32, 66));
        }
    }
}

/// The raised arm for the hat tip: shoulder, elbow out to the side, bony hand at the brim.
fn raised_arm(c: &mut Canvas, top: i32, hat_y: i32) {
    let shoulder = (24, top + 36);
    let elbow = (28, top + 29);
    let hand = (24, hat_y + 14);
    for pass in 0..2 {
        sleeve(c, shoulder, elbow, pass);
        sleeve(c, elbow, hand, pass);
    }
    // White cuff, then the bony hand pinching the brim.
    c.hline(hand.0, hand.1 + 2, 3, Rgba::rgb(250, 240, 214));
    c.rect(hand.0 - 1, hand.1 - 3, 5, 4, INK);
    c.rect(hand.0, hand.1 - 2, 3, 2, BONE);
}

fn draw(pose: Pose, blink: bool, tip: bool) -> Canvas {
    let mut c = Canvas::new(W, H);
    let pal = palette();
    let top = 5 - pose.bob;
    // Legs and cane first, so the coat tails fall in front of the hips.
    leg(&mut c, 14, top + 47, pose.back_foot, pose.back_lift, LEG_BACK);
    leg(&mut c, 18, top + 47, pose.front_foot, pose.front_lift, LEG);
    if tip {
        // The cane leans against the coat while the hand is up at the hat.
        cane(&mut c, 27, GROUND - 24, 29);
    } else {
        cane(&mut c, 26, top + 43, pose.cane_tip);
    }
    c.stamp(0, top + 33, if tip { &COAT_TIP } else { &COAT }, &pal);
    let mut face: Vec<String> = FACE.iter().map(|s| s.to_string()).collect();
    if blink {
        // Closed lids: bone where the sockets were, one dark line per eye.
        face[6] = "........KwWWWWWWWWWWWWWK..........".into();
        face[7] = "........KwWWOKKKOWOKKKOK..........".into();
        face[8] = "........KwWWWWWWWWWWWWWK..........".into();
    }
    let rows: Vec<&str> = face.iter().map(|s| s.as_str()).collect();
    c.stamp(0, top + 15, &rows, &pal);
    let hat_y = if tip { top - 4 } else { top };
    c.stamp(if tip { 1 } else { 0 }, hat_y, &HAT, &pal);
    if tip {
        raised_arm(&mut c, top, hat_y);
    }
    c
}

/// Frames, facing right:
/// 0 stand, 1 blink, 2-5 walk cycle, 6 tipping the hat (greeting).
pub fn frames() -> Vec<Canvas> {
    let stand = Pose { back_foot: 13, back_lift: 0, front_foot: 19, front_lift: 0, bob: 0, cane_tip: 27 };
    let contact_a = Pose { back_foot: 9, back_lift: 0, front_foot: 23, front_lift: 0, bob: 0, cane_tip: 29 };
    let pass_a = Pose { back_foot: 15, back_lift: 2, front_foot: 17, front_lift: 0, bob: 1, cane_tip: 26 };
    let contact_b = Pose { back_foot: 22, back_lift: 0, front_foot: 11, front_lift: 0, bob: 0, cane_tip: 24 };
    let pass_b = Pose { back_foot: 16, back_lift: 0, front_foot: 17, front_lift: 2, bob: 1, cane_tip: 27 };
    vec![
        draw(stand, false, false),
        draw(stand, true, false),
        draw(contact_a, false, false),
        draw(pass_a, false, false),
        draw(contact_b, false, false),
        draw(pass_b, false, false),
        draw(stand, false, true),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_rectangular_and_use_known_colours() {
        let pal = palette();
        for rows in [&HAT[..], &FACE[..], &COAT[..], &COAT_TIP[..]] {
            for r in rows {
                assert_eq!(r.len(), W, "{r}");
                for ch in r.chars() {
                    assert!(ch == '.' || pal.iter().any(|(k, _)| *k == ch), "unknown colour {ch:?} in {r}");
                }
            }
        }
    }

    #[test]
    fn frames_differ_where_they_should() {
        let f = frames();
        assert_eq!(f.len(), 7);
        assert_ne!(f[0].px, f[1].px, "blink");
        assert_ne!(f[2].px, f[4].px, "two different strides");
        assert_ne!(f[0].px, f[6].px, "hat tip");
        for c in &f {
            // Something stands on the floor row (the shoes).
            assert!((0..W as i32).any(|x| c.get(x, GROUND - 1).3 > 0), "feet on the ground");
            // Nothing is cut off at the top or sides.
            assert!((0..W as i32).all(|x| c.get(x, 0).3 == 0 || c.get(x, 0) == INK));
        }
    }
}

