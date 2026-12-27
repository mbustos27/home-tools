//! Box art loading off the main thread. Each picture is cropped to the frame's shape,
//! shrunk with a box filter and given the pixel-art treatment. Two sizes come back:
//! the small one for the wall and a big one for the game card.

use crate::pixel::{self, Canvas};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

pub const SMALL: (usize, usize) = (24, 34);
pub const BIG: (usize, usize) = (84, 118);

pub type Key = (usize, usize);

pub struct Done {
    pub key: Key,
    pub small: Option<Canvas>,
    pub big: Option<Canvas>,
}

pub struct Loader {
    tx: Sender<(Key, PathBuf)>,
    pub rx: Receiver<Done>,
}

/// Centre crop to the target aspect ratio.
pub fn crop_to_aspect(src: &Canvas, w: usize, h: usize) -> Canvas {
    if src.w == 0 || src.h == 0 {
        return src.clone();
    }
    let target = w as f32 / h as f32;
    let have = src.w as f32 / src.h as f32;
    let (cw, ch) = if have > target { (((src.h as f32) * target).round() as usize, src.h) } else { (src.w, ((src.w as f32) / target).round() as usize) };
    let (cw, ch) = (cw.clamp(1, src.w), ch.clamp(1, src.h));
    let (ox, oy) = ((src.w - cw) / 2, (src.h - ch) / 2);
    let mut out = Canvas::new(cw, ch);
    for y in 0..ch {
        let row = (oy + y) * src.w + ox;
        out.px[y * cw..(y + 1) * cw].copy_from_slice(&src.px[row..row + cw]);
    }
    out
}

pub fn prepare(src: &Canvas, size: (usize, usize), levels: u32) -> Canvas {
    let cropped = crop_to_aspect(src, size.0, size.1);
    pixel::pixelize(&pixel::downscale(&cropped, size.0, size.1), levels)
}

fn decode(path: &PathBuf) -> Option<Canvas> {
    let img = image::open(path).ok()?;
    // Very large scans are shrunk first so the box filter stays quick.
    let img = if img.width() > 800 || img.height() > 800 { img.thumbnail(800, 800) } else { img };
    let rgba = img.to_rgba8();
    Some(Canvas::from_rgba(rgba.width() as usize, rgba.height() as usize, rgba.as_raw()))
}

impl Loader {
    pub fn new(workers: usize) -> Loader {
        let (tx, jobs) = mpsc::channel::<(Key, PathBuf)>();
        let (done_tx, rx) = mpsc::channel::<Done>();
        let jobs = Arc::new(Mutex::new(jobs));
        for _ in 0..workers.max(1) {
            let jobs = Arc::clone(&jobs);
            let done_tx = done_tx.clone();
            std::thread::spawn(move || {
                loop {
                    let job = { jobs.lock().ok().and_then(|j| j.recv().ok()) };
                    let Some((key, path)) = job else { return };
                    let src = decode(&path);
                    let small = src.as_ref().map(|s| prepare(s, SMALL, 6));
                    let big = src.as_ref().map(|s| prepare(s, BIG, 9));
                    if done_tx.send(Done { key, small, big }).is_err() {
                        return;
                    }
                }
            });
        }
        Loader { tx, rx }
    }

    pub fn request(&self, key: Key, path: PathBuf) {
        let _ = self.tx.send((key, path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::Rgba;

    #[test]
    fn crop_keeps_the_centre_at_the_right_shape() {
        let mut wide = Canvas::new(100, 50);
        for y in 0..50 {
            for x in 0..100 {
                wide.px[y * 100 + x] = Rgba(x as u8, y as u8, 0, 255);
            }
        }
        let c = crop_to_aspect(&wide, 24, 34);
        assert_eq!(c.h, 50);
        assert_eq!(c.w, 35);
        assert_eq!(c.px[0].0, 32, "starts in from the left edge");
        let tall = crop_to_aspect(&Canvas::new(10, 100), 24, 34);
        assert_eq!((tall.w, tall.h), (10, 14));
        assert_eq!(prepare(&wide, SMALL, 6).w, 24);
    }

    #[test]
    fn missing_file_comes_back_empty_not_a_crash() {
        let l = Loader::new(1);
        l.request((0, 0), PathBuf::from("Z:/definitely/not/here.png"));
        let d = l.rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(d.key, (0, 0));
        assert!(d.small.is_none() && d.big.is_none());
    }
}
