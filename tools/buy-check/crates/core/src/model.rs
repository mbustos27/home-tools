//! The data the checks work on: the item being considered, the gear you own, and
//! (business edition) the buying policy.

use serde::{Deserialize, Serialize};

/// One product someone is thinking of buying, as read from its public listing.
/// Every field except `title` is optional: an unknown fact becomes a question in the
/// report, never a guess.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub title: String,
    /// Picks the "what should be in the box" list, e.g. `drive-enclosure`, `monitor`.
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub asin: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Revisions sold under near-identical listings. Plain names (`"D4-100200A"`) or,
    /// better, what differs: `{"model": "D4-100200A", "max_drive_tb": 22}`, so the
    /// checks can say whether the difference matters for your gear.
    #[serde(default)]
    pub revisions: Vec<Revision>,
    /// Which of `revisions` this listing is, when the listing says.
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub price: Option<f64>,
    #[serde(default)]
    pub shipping: Option<f64>,
    #[serde(default)]
    pub seller: Option<String>,
    #[serde(default)]
    pub ships_from: Option<String>,
    /// `new`, `renewed`, `used`, `open-box`, `for-parts`.
    #[serde(default)]
    pub condition: Option<String>,
    /// Whether the seller takes returns.
    #[serde(default)]
    pub returns_accepted: Option<bool>,
    /// An auction: the price shown is the current bid and can still rise.
    #[serde(default)]
    pub auction: Option<bool>,

    // Parts that go inside the PC
    /// Memory: `ddr4` or `ddr5`.
    #[serde(default)]
    pub memory_type: Option<String>,
    /// Memory: `dimm` (desktop) or `so-dimm` (laptop).
    #[serde(default)]
    pub memory_form: Option<String>,
    /// Memory: sticks in the kit.
    #[serde(default)]
    pub modules: Option<u32>,
    /// Memory: GB per stick.
    #[serde(default)]
    pub module_gb: Option<u32>,
    /// Memory: rated speed in MT/s (what "DDR5-6000" or "6000MHz" means).
    #[serde(default)]
    pub speed_mts: Option<u32>,
    /// M.2 drives: length code, e.g. 2280.
    #[serde(default)]
    pub m2_length: Option<u32>,
    /// M.2 drives and graphics cards: PCIe generation, e.g. 4 or 5.
    #[serde(default)]
    pub pcie_gen: Option<u8>,
    /// Graphics cards: the power supply the maker recommends, in watts.
    #[serde(default)]
    pub psu_watts: Option<u32>,
    /// Graphics cards: card length in mm.
    #[serde(default)]
    pub length_mm: Option<u32>,
    /// Peripherals: `bluetooth`, `receiver` (its own USB dongle) or `both`.
    #[serde(default)]
    pub wireless: Option<String>,
    /// Estimated delivery, `YYYY-MM-DD`.
    #[serde(default)]
    pub delivery_date: Option<String>,
    /// When it has to be here, `YYYY-MM-DD`.
    #[serde(default)]
    pub needed_by: Option<String>,
    /// What the listing says is in the box.
    #[serde(default)]
    pub includes: Vec<String>,
    /// What the listing says is NOT in the box.
    #[serde(default)]
    pub not_included: Vec<String>,

    // Drive bays (enclosures, docks, NAS)
    #[serde(default)]
    pub bays: Option<u32>,
    /// `3.5`, `2.5`, or `2.5/3.5` when the bay takes both without brackets.
    #[serde(default)]
    pub bay_size: Option<String>,
    /// `sata`, `nvme`, `sas`.
    #[serde(default)]
    pub bay_interface: Option<String>,

    /// How it connects to the computer, as a port id: `usb-c-10gbps`, `usb-a-5gbps`,
    /// `thunderbolt-4`, `hdmi`, `displayport`, `ethernet`.
    #[serde(default)]
    pub connection: Option<String>,
    /// `included`, `not-included`, or `bus` (powered by the cable).
    #[serde(default)]
    pub power: Option<String>,

    // Business edition
    #[serde(default)]
    pub expense_account: Option<String>,
    /// Whether the seller provides a business invoice.
    #[serde(default)]
    pub invoice: Option<bool>,

    #[serde(default)]
    pub notes: Option<String>,
}

/// Something you already own.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Gear {
    pub name: String,
    /// `drive`, `computer`, `monitor`, or an accessory kind such as `bracket-2.5-to-3.5`.
    pub kind: String,
    #[serde(default = "one")]
    pub qty: u32,
    #[serde(default)]
    pub model: Option<String>,
    /// Drives: `2.5`, `3.5`, `m.2`.
    #[serde(default)]
    pub form_factor: Option<String>,
    /// Drives: `sata`, `nvme`.
    #[serde(default)]
    pub interface: Option<String>,
    /// Drives that stay inside a computer and are not candidates for an enclosure.
    #[serde(default)]
    pub internal: bool,
    /// Computers: the port ids it has.
    #[serde(default)]
    pub ports: Vec<String>,
    /// Drives: nominal size in GB (a "1TB" drive is 1000).
    #[serde(default)]
    pub capacity_gb: Option<u32>,
    /// Power supplies (`kind = "psu"`): rated watts.
    #[serde(default)]
    pub watts: Option<u32>,
    /// Cases (`kind = "case"`): longest graphics card that fits, in mm.
    #[serde(default)]
    pub max_gpu_mm: Option<u32>,
    #[serde(default)]
    pub notes: Option<String>,
}

fn one() -> u32 {
    1
}

/// One revision of a product: just a name, or a name plus what differs.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum Revision {
    Name(String),
    Detail(RevisionDetail),
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RevisionDetail {
    pub model: String,
    /// Largest drive per bay this revision supports, in TB.
    #[serde(default)]
    pub max_drive_tb: Option<f64>,
    /// Any other difference, in words (shown in the report, not evaluated).
    #[serde(default)]
    pub notes: Option<String>,
}

impl Revision {
    pub fn model(&self) -> &str {
        match self {
            Revision::Name(n) => n,
            Revision::Detail(d) => &d.model,
        }
    }
    pub fn max_drive_tb(&self) -> Option<f64> {
        match self {
            Revision::Name(_) => None,
            Revision::Detail(d) => d.max_drive_tb,
        }
    }
    pub fn notes(&self) -> Option<&str> {
        match self {
            Revision::Name(_) => None,
            Revision::Detail(d) => d.notes.as_deref(),
        }
    }
}

/// Business buying rules. Everything is optional; an unset rule is not checked.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    /// Purchases above this total need someone's approval before buying.
    #[serde(default)]
    pub approval_over: Option<f64>,
    /// Ask for a seller that provides a business invoice.
    #[serde(default)]
    pub require_invoice: bool,
    /// Sellers the business already buys from.
    #[serde(default)]
    pub preferred_sellers: Vec<String>,
    /// The chart-of-accounts names an item's `expense_account` must come from.
    #[serde(default)]
    pub expense_accounts: Vec<String>,
}

/// The setup file: your gear, plus the buying policy for the business edition.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    #[serde(default)]
    pub gear: Vec<Gear>,
    #[serde(default)]
    pub policy: Option<Policy>,
    /// What `detect` read from this PC (hardware.toml, written by the program and
    /// kept apart from your own setup.toml).
    #[serde(skip)]
    pub hardware: Option<Hardware>,
    /// Why hardware.toml couldn't be read, if it couldn't (checks go on without it).
    #[serde(skip)]
    pub hardware_error: Option<String>,
}

/// This PC's insides, as `detect` reads them. Unknown fields are allowed: a file
/// written by a newer build must not stop an older one from checking anything.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct Hardware {
    #[serde(default)]
    pub board: String,
    #[serde(default)]
    pub cpu: String,
    #[serde(default)]
    pub ram: Vec<RamStick>,
    /// NVMe drives (each takes an M.2 slot).
    #[serde(default)]
    pub nvme: Vec<String>,
    /// SATA drives inside the PC (each takes a SATA port).
    #[serde(default)]
    pub sata: Vec<String>,
    #[serde(default)]
    pub gpus: Vec<String>,
    #[serde(default)]
    pub bluetooth: bool,
    /// When it was read, YYYY-MM-DD.
    #[serde(default)]
    pub read_on: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct RamStick {
    #[serde(default)]
    pub slot: String,
    pub capacity_gb: u32,
    /// `ddr4` or `ddr5`, when Windows says.
    #[serde(default)]
    pub memory_type: Option<String>,
    /// The speed it's running at now.
    #[serde(default)]
    pub speed_mts: Option<u32>,
    /// The speed it's rated for, from its part number (e.g. F5-6000J… → 6000).
    #[serde(default)]
    pub rated_mts: Option<u32>,
    #[serde(default)]
    pub part: String,
}

impl Hardware {
    pub fn from_toml(text: &str) -> Result<Hardware, String> {
        toml::from_str(text).map_err(|e| format!("hardware.toml: {e}"))
    }

    /// Graphics cards, leaving out the processor's own graphics and virtual displays.
    pub fn discrete_gpus(&self) -> Vec<&str> {
        self.gpus
            .iter()
            .map(String::as_str)
            .filter(|g| {
                let l = g.to_ascii_lowercase();
                (l.contains("rx ") || l.contains("rtx") || l.contains("gtx") || l.contains("arc") && l.contains("intel") || l.contains("quadro") || l.contains("radeon pro"))
                    && !l.contains("virtual")
                    && !l.contains("vega")
            })
            .collect()
    }

    /// Every installed stick is rated faster than it runs: EXPO/XMP is off.
    /// Returns (running, lowest rating). Mixed or unknown sticks give `None`.
    pub fn memory_below_rated(&self) -> Option<(u32, u32)> {
        let mut now = None;
        let mut rated = u32::MAX;
        for s in &self.ram {
            let (n, r) = (s.speed_mts?, s.rated_mts?);
            if now.is_some_and(|x| x != n) {
                return None;
            }
            now = Some(n);
            rated = rated.min(r);
        }
        let now = now?;
        (rated > now + 100).then_some((now, rated))
    }
}

impl Setup {
    pub fn from_toml(text: &str) -> Result<Setup, String> {
        toml::from_str(text).map_err(|e| format!("setup file: {e}"))
    }
}

impl Item {
    pub fn from_json(text: &str) -> Result<Item, String> {
        let item: Item = serde_json::from_str(text).map_err(|e| format!("item file: {e}"))?;
        item.validate()?;
        Ok(item)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.title.trim().is_empty() {
            return Err("item file: title is empty".into());
        }
        for (name, value) in [("delivery_date", &self.delivery_date), ("needed_by", &self.needed_by)] {
            if let Some(v) = value {
                if !crate::date::is_valid(v) {
                    return Err(format!("item file: {name} must be YYYY-MM-DD, got {v:?}"));
                }
            }
        }
        for r in &self.revisions {
            if r.model().trim().is_empty() {
                return Err("item file: a revision has no model".into());
            }
            if r.max_drive_tb().is_some_and(|t| !t.is_finite() || t <= 0.0) {
                return Err(format!("item file: revision {}'s max_drive_tb must be above 0", r.model()));
            }
        }
        for (name, value) in [("price", self.price), ("shipping", self.shipping)] {
            if let Some(v) = value {
                if !v.is_finite() || v < 0.0 {
                    return Err(format!("item file: {name} must be a positive number"));
                }
            }
        }
        Ok(())
    }

    /// Item price plus shipping, when the price is known.
    pub fn total(&self) -> Option<f64> {
        self.price.map(|p| p + self.shipping.unwrap_or(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_fields_are_refused() {
        let err = Item::from_json(r#"{"title":"x","prise":10}"#).unwrap_err();
        assert!(err.contains("prise"), "{err}");
    }

    #[test]
    fn bad_dates_and_prices_are_refused() {
        assert!(Item::from_json(r#"{"title":"x","needed_by":"soon"}"#).is_err());
        assert!(Item::from_json(r#"{"title":"x","price":-1}"#).is_err());
        assert!(Item::from_json(r#"{"title":"  "}"#).is_err());
    }

    #[test]
    fn gear_qty_defaults_to_one() {
        let s = Setup::from_toml("[[gear]]\nname = \"SSD\"\nkind = \"drive\"\n").unwrap();
        assert_eq!(s.gear[0].qty, 1);
    }
}
