//! Where shop-hub keeps its files: `%APPDATA%\shop-hub` unless `SHOP_HUB_DATA_DIR` says otherwise.

use std::ffi::OsString;
use std::path::PathBuf;

use crate::error::{Error, Result};

/// Environment variable that overrides the data directory (tests, portable use).
pub const DATA_DIR_ENV: &str = "SHOP_HUB_DATA_DIR";
/// Folder name under `%APPDATA%`.
pub const APP_DIR_NAME: &str = "shop-hub";
/// The database file inside the data directory.
pub const DB_FILE: &str = "shop.db";
/// The keys file inside the data directory (carrier and eBay keys; never printed).
pub const KEYS_FILE: &str = "keys.toml";

/// The data directory, from the environment. Does not create it.
pub fn data_dir() -> Result<PathBuf> {
    resolve_data_dir(std::env::var_os(DATA_DIR_ENV), std::env::var_os("APPDATA"))
}

/// The data directory from explicit values (pure, for tests): a non-empty override wins,
/// otherwise `<appdata>\shop-hub`.
pub fn resolve_data_dir(override_dir: Option<OsString>, appdata: Option<OsString>) -> Result<PathBuf> {
    if let Some(dir) = override_dir.filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    match appdata.filter(|d| !d.is_empty()) {
        Some(base) => Ok(PathBuf::from(base).join(APP_DIR_NAME)),
        None => Err(Error::Storage(format!(
            "APPDATA is not set; set {DATA_DIR_ENV} to the folder shop-hub should use"
        ))),
    }
}

/// The data directory, created if missing.
pub fn ensure_data_dir() -> Result<PathBuf> {
    let dir = data_dir()?;
    std::fs::create_dir_all(&dir)
        .map_err(|e| Error::Storage(format!("cannot create {}: {e}", dir.display())))?;
    Ok(dir)
}

/// `<data dir>\shop.db`. Does not create anything.
pub fn db_path() -> Result<PathBuf> {
    Ok(data_dir()?.join(DB_FILE))
}

/// `<data dir>\keys.toml`. Does not create anything.
pub fn keys_path() -> Result<PathBuf> {
    Ok(data_dir()?.join(KEYS_FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_wins() {
        let p = resolve_data_dir(Some("D:\\portable\\sh".into()), Some("C:\\Users\\x\\AppData\\Roaming".into()));
        assert_eq!(p.unwrap(), PathBuf::from("D:\\portable\\sh"));
    }

    #[test]
    fn empty_override_falls_back_to_appdata() {
        let p = resolve_data_dir(Some("".into()), Some("C:\\Users\\x\\AppData\\Roaming".into())).unwrap();
        assert_eq!(p, PathBuf::from("C:\\Users\\x\\AppData\\Roaming").join("shop-hub"));
    }

    #[test]
    fn appdata_default() {
        let p = resolve_data_dir(None, Some("C:\\R".into())).unwrap();
        assert_eq!(p, PathBuf::from("C:\\R").join(APP_DIR_NAME));
        assert_eq!(p.join(DB_FILE), PathBuf::from("C:\\R").join("shop-hub").join("shop.db"));
    }

    #[test]
    fn nothing_set_is_an_error_not_a_panic() {
        let e = resolve_data_dir(None, None).unwrap_err();
        assert!(e.message().contains(DATA_DIR_ENV));
        assert!(resolve_data_dir(Some("".into()), Some("".into())).is_err());
    }
}
