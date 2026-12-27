//! Word tables. Kept short on purpose: each entry is here because a real caption needed it.
//! Users add their own in `<data folder>\words.json` (see `Extra`).

use serde::Deserialize;

/// Phrases TikTok captions use that never describe the product. Removed before anything else,
/// longest first, so "tiktok made me buy it" goes before "buy".
pub const SLANG: &[&str] = &[
    "tiktok made me buy it", "tiktokmademebuyit", "amazon made me buy it", "made me buy it",
    "run don't walk", "run dont walk", "run do not walk", "link in bio", "linked in bio", "in my bio",
    "in my amazon storefront", "in my storefront", "amazon storefront", "game changer", "gamechanger",
    "life changing", "life changer", "must have", "must-have", "musthave", "you need this", "you need these",
    "you need one", "need this", "best purchase", "best thing i ever bought", "worth every penny",
    "this is your sign", "your sign to", "add to cart", "add to cart now", "tiktok shop", "shop now",
    "on sale", "flash sale", "free shipping", "for real", "no way", "not sponsored", "not gatekeeping", "gatekeeping",
    "i'm obsessed", "im obsessed", "so obsessed", "obsessed", "amazon finds", "amazon find", "amazon must haves",
    "home finds", "found it on amazon", "did you know", "wait for it", "watch till the end",
    "pov", "fyp", "viral", "trending", "dupe", "dupes", "haul", "unboxing", "review", "honest review",
];

/// Single words that carry no product meaning.
pub const STOP: &[&str] = &[
    "a", "an", "the", "this", "that", "these", "those", "my", "your", "our", "their", "i", "me", "we", "you",
    "it", "its", "it's", "is", "are", "was", "were", "be", "been", "am", "do", "does", "did", "have", "has",
    "had", "so", "and", "or", "but", "for", "of", "to", "in", "on", "at", "with", "by", "from", "as", "just",
    "really", "very", "too", "also", "all", "any", "some", "get", "got", "only", "can", "will", "would",
    "should", "could", "not", "no", "yes", "up", "out", "about", "into", "than", "then", "them", "they",
    "he", "she", "his", "her", "what", "which", "who", "when", "where", "why", "how", "if", "because",
    "like", "love", "loving", "loved", "new", "now", "one", "more", "most", "best", "good", "great",
    "amazing", "cute", "little", "super", "ok", "okay", "here", "there", "go", "going", "make", "made",
    "buy", "bought", "need", "needs", "want", "wants", "using", "try", "tried", "day", "every", "everything",
    "thing", "things", "stuff", "item", "items", "product", "products", "link", "shop", "store", "order",
    "ordered", "price", "omg", "wow", "lol", "literally", "honestly", "obsessed", "bestie", "girlies", "yall",
    "y'all", "guys", "finally", "ever", "cheap", "affordable", "budget", "deal", "deals", "sale",
    "shipping", "available", "click", "comment", "follow", "save", "share", "video", "part", "tiktok",
    "amazon", "temu", "aliexpress", "dont", "don't", "im", "i'm", "ive", "i've", "isnt", "wasnt", "it’s",
    "found", "finds", "find", "favorite", "fav", "obsession", "worth", "who", "else", "sooo", "soo",
    "perfect", "literally", "actually", "absolutely", "insane", "crazy", "seriously", "years", "life",
    "everyone", "anyone", "someone", "people", "today", "yesterday", "week", "first", "last", "time",
    "need", "use", "used", "works", "work", "working", "help", "helps", "easy", "easier", "better",
    "way", "ways", "look", "looks", "see", "wait", "know", "think", "feel", "keep", "keeps",
    "came", "comes", "come", "show", "showing", "check", "via", "w", "u", "ur", "rn", "tbh", "ngl",
    "fr", "lowkey", "highkey", "vs", "x", "under", "over", "name", "looking", "something", "lifesaver",
    "minutes", "hours", "morning", "sitting", "thought", "husband", "wife", "boyfriend", "girlfriend", "changed",
    "forever", "routine", "whole", "cleaned", "color", "colors", "colour", "colours", "wear", "wearing",
];

/// Hashtags that name a kind of product. They are kept as a hint, never as search words,
/// and fill the broad search when the caption names nothing.
pub const CATEGORY_TAGS: &[(&str, &str)] = &[
    ("kitchenfinds", "kitchen gadget"), ("kitchengadgets", "kitchen gadget"), ("kitchenhacks", "kitchen gadget"),
    ("cleaningtok", "cleaning tool"), ("cleaninghacks", "cleaning tool"), ("cleaningfinds", "cleaning tool"),
    ("homefinds", "home decor"), ("homedecor", "home decor"), ("roomdecor", "room decor"),
    ("organization", "organizer"), ("organizationfinds", "organizer"), ("organizedhome", "organizer"),
    ("beautyfinds", "beauty tool"), ("makeuphacks", "makeup tool"), ("skincare", "skincare"),
    ("hairhacks", "hair tool"), ("hairtok", "hair tool"), ("techfinds", "gadget"), ("techtok", "gadget"),
    ("gadgets", "gadget"), ("carfinds", "car accessories"), ("cartok", "car accessories"),
    ("caraccessories", "car accessories"), ("petfinds", "pet supplies"), ("dogsoftiktok", "dog supplies"),
    ("catsoftiktok", "cat supplies"), ("gymtok", "fitness gear"), ("fitnessfinds", "fitness gear"),
    ("desksetup", "desk accessories"), ("officefinds", "desk accessories"), ("campingfinds", "camping gear"),
    ("momhacks", "baby products"), ("babyfinds", "baby products"), ("travelfinds", "travel accessories"),
    ("bathroomfinds", "bathroom accessories"), ("fashionfinds", "fashion"), ("jewelryfinds", "jewelry"),
];

/// Brand names mapped to a plain description, so searches find the generic item instead of
/// fake-brand listings. An empty description means: drop the brand word, describe nothing.
pub const BRANDS: &[(&str, &str)] = &[
    ("stanley quencher", "tumbler handle straw lid"), ("stanley cup", "tumbler handle straw lid"),
    ("stanley", "tumbler handle straw lid"), ("owala", "water bottle straw lid"),
    ("hydro flask", "insulated water bottle"), ("hydroflask", "insulated water bottle"), ("yeti", "insulated tumbler"),
    ("dyson airwrap", "hot air brush hair styler"), ("airwrap", "hot air brush hair styler"),
    ("shark flexstyle", "hot air brush hair styler"), ("dyson", ""), ("shark", ""),
    ("lululemon belt bag", "belt bag crossbody"), ("everywhere belt bag", "belt bag crossbody"), ("lululemon", ""),
    ("airpods", "wireless earbuds"), ("apple watch", "smart watch"), ("apple", ""),
    ("ninja creami", "ice cream maker"), ("ninja", ""), ("skims", "shapewear"), ("uggs", "suede slippers"),
    ("ugg", "suede slippers"), ("tasman", "suede slippers platform"), ("crocs", "clogs"), ("beats", "headphones"),
    ("sol de janeiro", "body mist"), ("dior lip oil", "lip oil"), ("dior", ""), ("le creuset", "enameled dutch oven"),
    ("jellycat", "plush toy"), ("squishmallows", "plush toy"), ("squishmallow", "plush toy"),
    ("labubu", "plush keychain figure"), ("lego", "building blocks"), ("kitchenaid", ""), ("keurig", "coffee maker"),
    ("nespresso", "coffee machine"), ("nike", ""), ("adidas", ""), ("new balance", ""), ("on cloud", "running shoes"),
    ("hoka", "running shoes"), ("birkenstock", "cork footbed sandals"), ("yeti rambler", "insulated tumbler"),
    ("olaplex", "hair treatment"), ("laneige", "lip mask"), ("cerave", ""), ("drunk elephant", ""), ("rhode", ""),
];

/// Item kinds where listings on these sites often lack the US safety marks.
pub const SAFETY: &[&str] = &[
    "charger", "charging", "battery", "batteries", "power bank", "powerbank", "heater", "helmet", "car seat",
    "crib", "baby", "toddler", "kids", "infant", "pacifier", "teether", "lipstick", "lip", "serum", "face cream", "eye cream",
    "sunscreen", "makeup", "mascara", "eyelash", "hair dryer", "straightener", "curling iron", "styler",
    "extension cord", "power strip", "space heater", "e-bike", "scooter", "hoverboard",
];

/// Two-word names that must stay together ("can" and "free" are filler words on their own).
pub const COMPOUNDS: &[&str] = &["trash can", "watering can", "can opener", "hands free", "night light", "ring light", "power bank"];

/// Product nouns. A word here is weighted higher and can head the broad search.
pub const NOUNS: &[&str] = &[
    "blender", "tumbler", "bottle", "cup", "mug", "lamp", "light", "lights", "bag", "backpack", "wallet",
    "case", "stand", "holder", "organizer", "rack", "shelf", "hook", "hooks", "mat", "rug", "pillow",
    "blanket", "sheets", "towel", "brush", "comb", "dryer", "straightener", "curler", "styler", "mirror",
    "scale", "kettle", "pan", "pot", "knife", "cutter", "slicer", "peeler", "grater", "chopper", "spatula",
    "tongs", "whisk", "container", "containers", "jar", "jars", "dispenser", "sprayer", "mop", "broom",
    "vacuum", "cleaner", "scrubber", "sponge", "cloth", "duster", "humidifier", "diffuser", "purifier",
    "fan", "heater", "projector", "speaker", "earbuds", "headphones", "charger", "cable", "adapter",
    "keyboard", "mouse", "monitor", "webcam", "tripod", "necklace", "bracelet", "earrings", "ring", "watch",
    "sunglasses", "hat", "beanie", "cap", "scarf", "gloves", "socks", "slippers", "shoes", "sneakers",
    "boots", "sandals", "clogs", "jacket", "hoodie", "sweater", "dress", "skirt", "pants", "leggings",
    "shorts", "shapewear", "bodysuit", "bra", "shirt", "pajamas", "robe", "apron", "toy", "plush",
    "puzzle", "figure", "couch", "sofa", "corrector", "brace", "roller", "printer", "keychain", "stickers", "notebook", "pen", "pens", "planner", "frame", "vase",
    "candle", "clock", "curtain", "curtains", "hanger", "hangers", "basket", "bin", "bins", "box", "drawer",
    "tray", "bowl", "plate", "straw", "lid", "kit", "drill", "screwdriver", "flashlight", "lantern", "tent",
    "chair", "table", "desk", "mattress", "topper", "massager", "roller", "trimmer", "shaver", "razor",
    "tweezers", "polish", "lipstick", "gloss", "oil", "serum", "cream", "mask", "patches", "sunscreen",
    "perfume", "mist", "spray", "stylus", "mount", "cover", "protector", "strip", "strips", "sensor",
    "camera", "doorbell", "lock", "timer", "thermometer", "feeder", "leash", "collar", "harness", "carrier",
    "helmet", "flask", "cooler", "grill", "fryer", "maker", "machine", "press", "grinder", "opener",
    "sealer", "glass", "glasses", "bench", "board", "stool", "cart", "pump", "nozzle", "hose", "bulb",
    "bulbs", "fridge", "printer", "label", "labels", "organiser", "caddy", "dock", "pad", "pads",
    "cushion", "sleeve", "pouch", "tote", "purse", "clip", "clips", "claw", "headband", "scrunchie",
    "wig", "extensions", "lashes", "liner", "pencil", "palette", "blush", "bronzer", "foundation",
    "primer", "remover", "shampoo", "conditioner", "soap", "lotion", "balm", "stick", "rod", "reel",
    "jumpsuit", "tracksuit", "vest", "coat", "cardigan", "blouse", "jeans", "bikini", "swimsuit",
    "earring", "pendant", "anklet", "charm", "charms", "figurine", "lego", "blocks", "game", "controller",
];

/// Describing words used only to split run-together hashtags such as `#minifridge`.
pub const MODIFIERS: &[&str] = &[
    "mini", "portable", "electric", "wireless", "rechargeable", "usb", "led", "smart", "magnetic",
    "foldable", "cordless", "waterproof", "ice", "air", "hair", "phone", "car", "desk", "kitchen",
    "bathroom", "shower", "makeup", "fridge", "coffee", "water", "pet", "dog", "cat", "baby", "travel",
    "sunset", "night", "wall", "floor", "door", "lip", "face", "eye", "nail", "body", "back", "neck",
    "foot", "hand", "cleaning", "storage", "cable", "laptop", "gaming", "steam", "heated", "cooling",
];

/// The user's own additions, read from `words.json` in the data folder when it exists.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
pub struct Extra {
    pub slang: Vec<String>,
    pub stop: Vec<String>,
    /// `[["brand name", "plain description"], ...]`
    pub brands: Vec<(String, String)>,
    pub nouns: Vec<String>,
}

impl Extra {
    pub fn parse(json: &str) -> Result<Extra, String> {
        serde_json::from_str(json).map_err(|e| format!("words.json could not be read: {e}"))
    }
}
