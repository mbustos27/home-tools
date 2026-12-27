//! Usefulness review: runs caption and share-text styles seen on TikTok product posts through the
//! clue reader and prints the searches, so weak clues show up. These inputs are written for the
//! review in the usual TikTok styles; none is copied from a real post.
//! Run: cargo run -p tok_core --example review

use tok_core::{craft, Extra, Input};

const CASES: &[(&str, &str, &str)] = &[
    // (what it is, pasted text, caption)
    ("shop share", "Check out this product on TikTok Shop! Portable Neck Fan Bladeless Hands Free USB Rechargeable 3 Speeds https://vm.tiktok.com/ZMh1a2b3c/", ""),
    ("shop pdp link only", "https://www.tiktok.com/shop/pdp/sunset-lamp-projection-led-16-colors-remote/1729587263519048", ""),
    ("video share, chatty caption", "https://www.tiktok.com/@cozyhome/video/7448123456789012345", "POV: you finally found the cloud couch dupe for under $300 😭😭 run don't walk #cloudcouch #homedecor #tiktokmademebuyit #fyp"),
    ("no product words", "", "wait for it 😂 my friend thought I was crazy #fyp #viral #tiktokmademebuyit"),
    ("category tag only", "", "this changed my cleaning routine forever 🧽✨ #cleaningtok #cleanwithme"),
    ("brand dupe", "", "the Dyson Airwrap dupe that actually works?? only $39 #airwrapdupe #hairtok"),
    ("Stanley", "", "Stanley Quencher 40oz dupe in every color 💕 #stanleycup #stanleydupe"),
    ("caption with sizes", "", "This 2-in-1 electric spin scrubber with 8 brush heads cleaned my whole bathroom #cleaninghacks #spinscrubber"),
    ("amazon link + comment", "https://www.amazon.com/Ice-Roller-Face-Eye-Puffiness/dp/B07XYZ1234 where did you get the face roller?", ""),
    ("temu link", "https://www.temu.com/us/car-trash-can-with-lid-leakproof-mini-g-601099523456789.html", ""),
    ("long story caption", "", "I've been looking for something to help with my back pain from sitting at a desk all day and this posture corrector has honestly been a lifesaver, I wear it for 30 minutes every morning #posturecorrector #backpain #wfh"),
    ("emoji heavy", "", "✨🍓 strawberry milk mug 🍓✨ ceramic 350ml 🎀 #cutemug #kitchenfinds #aesthetic"),
    ("comment paste", "omg what is the name of that little label maker?? \n @creator it's the bluetooth thermal label printer from tiktok shop", ""),
    ("OCR-like text", "", ""),
    ("feed screenshot", "", ""),
];

// Text Windows OCR reads off a whole feed screenshot: the app's tabs and counters around the post.
const FEED: &str = "Following  For You\nLIVE\n12.4K\n318\nShare\n@cozyfinds · 2d\nthis lamp is everything #sunsetlamp #roomdecor\n♫ original sound - cozyfinds\nSee translation\nSunset Projection Lamp 16 Colors\n$12.99 · 5.2K sold · 4.8 (1,203)\nShop now\nHome  Friends  +  Inbox  Profile\nAdd comment...";

const OCR: &str = "MAGNETIC\nPHONE HOLDER\n360° Rotation  Strong Magnet\nFOR CAR";

fn main() {
    for (name, pasted, caption) in CASES {
        let screen = match *name {
            "OCR-like text" => vec![OCR.to_string()],
            "feed screenshot" => vec![FEED.to_string()],
            _ => vec![],
        };
        let c = craft(
            &Input { pasted: pasted.to_string(), caption: (!caption.is_empty()).then(|| caption.to_string()), screen },
            &Extra::default(),
        );
        println!("== {name}");
        for r in &c.ladder {
            println!("   {:<6} {}", r.name, r.query);
        }
        if c.ladder.is_empty() {
            println!("   (no searches)");
        }
        for l in &c.clues {
            println!("   [{}] {}", l.label, l.words.join(" "));
        }
        if !c.brands.is_empty() || c.safety || !c.hints.is_empty() {
            println!("   brands={:?} safety={} hints={:?} specs={:?}", c.brands.iter().map(|b| &b.0).collect::<Vec<_>>(), c.safety, c.hints, c.specs);
        }
    }
}
