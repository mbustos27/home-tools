//! The `shop` command line (clap).

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "shop",
    version,
    about = "shop-hub: a local, read-only shopping manager. Packages, a watchlist with price alerts, the best real price across stores, and return and warranty deadlines.",
    after_help = "Data: %APPDATA%\\shop-hub (or SHOP_HUB_DATA_DIR). shop-hub never buys, never touches a cart and never signs in to a store."
)]
pub struct Cli {
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Debug, Subcommand)]
pub enum Cmd {
    /// Products to follow: one product read per check, at most every 6 hours.
    #[command(subcommand)]
    Watch(WatchCmd),
    /// Offers for one exact product across stores, ranked by real total.
    #[command(subcommand)]
    Offers(OffersCmd),
    /// Live Shopify Global Catalog search. Results are shown, never stored.
    Find(FindArgs),
    /// Orders from receipt emails (see docs/SCAN.md).
    #[command(subcommand)]
    Orders(OrdersCmd),
    /// Packages: carrier from the number, the carrier's link, status where you have keys.
    #[command(subcommand)]
    Track(TrackCmd),
    /// Return and warranty deadlines.
    Deadlines(DeadlinesArgs),
    /// Deadlines from email: returns, trials, renewals, bills. The same commands as `deadlines` (shop inbox help).
    #[command(disable_help_flag = true, disable_help_subcommand = true)]
    Inbox {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// What a purchase needs to work with the gear you own (shop gear help). --business first for the business list.
    #[command(disable_help_flag = true, disable_help_subcommand = true)]
    Gear {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Gifts across store catalogs, within a budget (shop gift help).
    #[command(disable_help_flag = true, disable_help_subcommand = true)]
    Gift {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// One search across resale sites, and searches from a caption or screenshot (shop resale help).
    #[command(disable_help_flag = true, disable_help_subcommand = true)]
    Resale {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Packages arriving by tomorrow and deadlines in the next 7 days, at most three, for a launcher to show.
    Today {
        #[arg(long)]
        json: bool,
    },
    /// Everything due: watched items, package lookups (where keys exist), deadline reminders;
    /// then a toast for new alerts.
    Check(CheckArgs),
    /// Alerts (unseen ones unless --all).
    Alerts(AlertsArgs),
    /// Which API keys are set. Never their values.
    #[command(subcommand)]
    Keys(KeysCmd),
    /// The daily copies of the database, or put one in place of it: shop restore 1 --yes.
    Restore {
        /// A number from the list, or a file.
        copy: Option<String>,
        #[arg(long)]
        yes: bool,
    },
    /// The window on 127.0.0.1.
    Ui(UiArgs),
    /// Windows toasts for new alerts.
    #[command(subcommand)]
    Toasts(ToastsCmd),
}

#[derive(Debug, Subcommand)]
pub enum WatchCmd {
    /// Watch a product page. Nothing is read until the first check.
    Add {
        /// The product page (https).
        url: String,
        /// The option to follow, as the store names it ("Matte Black").
        #[arg(long)]
        variant: Option<String>,
        /// Alert at or below this price, in dollars ("45" or "45.00").
        #[arg(long)]
        target: Option<String>,
        /// Hours between automatic checks (6 to 720; default 12 or config.toml's default_check_hours).
        #[arg(long)]
        every: Option<u32>,
    },
    /// Watched items with their latest price.
    List {
        /// Include items no longer watched.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// Read watched items now: one product read each, under every fetch rule.
    Check {
        /// Only this item.
        #[arg(long)]
        id: Option<i64>,
        /// Only items whose next check is due.
        #[arg(long, conflicts_with = "id")]
        due: bool,
        /// Show every request made.
        #[arg(long, short)]
        verbose: bool,
        #[arg(long)]
        json: bool,
    },
    /// Stop watching an item (its price history is kept unless --purge).
    Rm {
        id: i64,
        /// Delete the item and its price history.
        #[arg(long)]
        purge: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum OffersCmd {
    /// Import offers.json (written by a research agent or by hand).
    Import { file: PathBuf },
    /// One group's offers, best real total first, with the reasons.
    Show {
        group: String,
        #[arg(long)]
        json: bool,
    },
    /// The comparison groups.
    Groups {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
pub struct FindArgs {
    /// What to search for.
    #[arg(required = true, num_args = 1..)]
    pub query: Vec<String>,
    /// Most results (1 to 50).
    #[arg(long, default_value_t = 10)]
    pub limit: u32,
}

#[derive(Debug, Subcommand)]
pub enum OrdersCmd {
    /// Ingest orders.json (written by Claude from receipt emails, see docs/SCAN.md).
    Ingest { file: PathBuf },
    /// Orders with their packages and deadlines.
    List {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum TrackCmd {
    /// Add a tracking number. The carrier comes from the number.
    Add {
        number: String,
        /// The order it belongs to (order:<store-host>:<order-no>).
        #[arg(long)]
        order: Option<String>,
        /// The carrier, when the number alone doesn't say ("UPS", "Royal Mail").
        #[arg(long)]
        carrier: Option<String>,
    },
    /// Packages with status and the carrier's link.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Look packages up now with your own keys (link only without them).
    Refresh {
        /// Only this number.
        number: Option<String>,
    },
}

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct DeadlinesArgs {
    #[command(subcommand)]
    pub cmd: Option<DeadlinesCmd>,
    /// Show deadlines due within this many days (and any already passed).
    #[arg(long, default_value_t = 14)]
    pub days: u32,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Subcommand)]
pub enum DeadlinesCmd {
    /// Mark a deadline done (returned, claimed, or no longer needed).
    Done { id: i64 },
}

#[derive(Debug, Args)]
pub struct CheckArgs {
    /// Show every request made.
    #[arg(long, short)]
    pub verbose: bool,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct AlertsArgs {
    #[command(subcommand)]
    pub cmd: Option<AlertsCmd>,
    /// Include alerts already seen.
    #[arg(long)]
    pub all: bool,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Subcommand)]
pub enum AlertsCmd {
    /// Mark an alert seen ("all" for every unseen alert).
    Seen { id: String },
}

#[derive(Debug, Subcommand)]
pub enum KeysCmd {
    /// Which keys are set and where they are read from. Never the values.
    Status {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
pub struct UiArgs {
    #[arg(long, default_value_t = shop_ui::DEFAULT_PORT)]
    pub port: u16,
    /// Don't open the browser.
    #[arg(long)]
    pub no_open: bool,
}

#[derive(Debug, Subcommand)]
pub enum ToastsCmd {
    /// Let shop-hub show Windows toasts: writes one per-user registry value (HKCU, no admin).
    Register,
    /// Remove exactly what register wrote.
    Unregister,
    /// Whether toasts are set up.
    Status,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn the_command_line_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_the_documented_forms() {
        let ok = [
            vec!["shop", "watch", "add", "https://s.example.com/products/a", "--variant", "Matte Black", "--target", "50", "--every", "12"],
            vec!["shop", "watch", "check", "--id", "1"],
            vec!["shop", "watch", "check", "--due"],
            vec!["shop", "watch", "rm", "3"],
            vec!["shop", "offers", "import", "offers.json"],
            vec!["shop", "offers", "show", "lamp9-solid-black", "--json"],
            vec!["shop", "find", "lamp9", "lamp"],
            vec!["shop", "orders", "ingest", "orders.json"],
            vec!["shop", "track", "add", "1Z5R89390357567127", "--order", "order:s.example.com:1001"],
            vec!["shop", "track", "refresh"],
            vec!["shop", "deadlines", "--days", "30"],
            vec!["shop", "deadlines", "done", "4"],
            vec!["shop", "alerts", "--all"],
            vec!["shop", "alerts", "seen", "all"],
            vec!["shop", "check"],
            vec!["shop", "keys", "status"],
            vec!["shop", "ui", "--port", "8791", "--no-open"],
            vec!["shop", "toasts", "status"],
        ];
        for args in ok {
            Cli::try_parse_from(&args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
        }
        assert!(Cli::try_parse_from(["shop", "watch", "check", "--id", "1", "--due"]).is_err());
        assert!(Cli::try_parse_from(["shop", "find"]).is_err());
    }
}
