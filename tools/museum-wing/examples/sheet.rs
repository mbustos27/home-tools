//! Writes the curator's frames side by side, enlarged, for checking the sprite by eye:
//! `cargo run --example sheet -- shots/catrin-sheet.png`
use museum_wing::catrin;

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "catrin-sheet.png".into());
    let frames = catrin::frames();
    let k = 6u32;
    let (fw, fh) = (catrin::W as u32, catrin::H as u32);
    let mut img = image::RgbaImage::from_pixel((fw + 4) * k * frames.len() as u32, fh * k, image::Rgba([96, 60, 72, 255]));
    for (i, f) in frames.iter().enumerate() {
        for y in 0..fh {
            for x in 0..fw {
                let p = f.px[(y * fw + x) as usize];
                if p.3 == 0 {
                    continue;
                }
                for dy in 0..k {
                    for dx in 0..k {
                        img.put_pixel(i as u32 * (fw + 4) * k + x * k + dx, y * k + dy, image::Rgba([p.0, p.1, p.2, 255]));
                    }
                }
            }
        }
    }
    img.save(&out).expect("save");
    println!("Saved {out}");
}
