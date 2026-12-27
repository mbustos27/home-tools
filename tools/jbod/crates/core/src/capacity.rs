//! capacity: used space against each drive's guardrail, growth from the history log, and where a given size would fit.
use serde::Serialize;

use crate::clock::parse_local;
use crate::model::{records_for, serial_is_shared};
use crate::types::{Drive, Fleet, HistoryRecord};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Row {
    pub name: String,
    pub letters: Vec<String>,
    pub kind: String,
    pub expected: String,
    #[serde(rename = "usedGB")]
    pub used_gb: f64,
    #[serde(rename = "freeGB")]
    pub free_gb: Option<f64>,
    #[serde(rename = "usedPercent")]
    pub used_percent: Option<f64>,
    #[serde(rename = "limitPercent")]
    pub limit_percent: Option<f64>,
    #[serde(rename = "headroomGB")]
    pub headroom_gb: Option<f64>,
    #[serde(rename = "growthGBPerDay")]
    pub growth_gb_per_day: Option<f64>,
    #[serde(rename = "daysToLimit")]
    pub days_to_limit: Option<i64>,
}

/// GB that can still be written before the drive passes its guardrail (negative when it already has).
pub fn headroom_gb(d: &Drive) -> Option<f64> {
    let used = d.used_gb?;
    let size = used + d.free_gb.unwrap_or(0.0);
    let limit = d.limit_percent?;
    if size == 0.0 {
        return None;
    }
    Some(((size * limit / 100.0 - used) * 10.0).round() / 10.0)
}

/// From the oldest and newest history records that carry usedGB, at least a day apart. None when there is not enough history.
pub fn growth_gb_per_day(records: &[HistoryRecord]) -> Option<f64> {
    let mut pts: Vec<(i64, f64)> = records.iter().filter_map(|r| Some((parse_local(&r.t)?, r.used_gb?))).collect();
    if pts.len() < 2 {
        return None;
    }
    pts.sort_by_key(|p| p.0);
    let days = (pts[pts.len() - 1].0 - pts[0].0) as f64 / 86_400.0;
    if days < 1.0 {
        return None;
    }
    Some((((pts[pts.len() - 1].1 - pts[0].1) / days) * 100.0).round() / 100.0)
}

pub fn rows(fleet: &Fleet, hist: &std::collections::BTreeMap<String, Vec<HistoryRecord>>) -> Vec<Row> {
    rows_by_identity(fleet, hist).into_iter().map(|(_, row)| row).collect()
}

/// The same rows, each with the identity of its drive, so a window can join a row to a drive without trusting a name two drives can share.
pub fn rows_by_identity(fleet: &Fleet, hist: &std::collections::BTreeMap<String, Vec<HistoryRecord>>) -> Vec<(String, Row)> {
    fleet
        .drives
        .iter()
        .filter(|d| d.connected && d.used_gb.is_some())
        .map(|d| {
            let h = headroom_gb(d);
            let records: Vec<HistoryRecord> = records_for(hist, &d.serial, &d.identity, &d.name, serial_is_shared(fleet, d)).into_iter().cloned().collect();
            let g = growth_gb_per_day(&records);
            let days = match (h, g) {
                (Some(h), Some(g)) if g > 0.0 && h > 0.0 => Some((h / g).round() as i64),
                _ => None,
            };
            let row = Row {
                name: d.name.clone(),
                letters: d.letters.clone(),
                kind: d.kind.clone(),
                expected: d.expected.clone(),
                used_gb: d.used_gb.unwrap_or(0.0),
                free_gb: d.free_gb,
                used_percent: d.used_percent,
                limit_percent: d.limit_percent,
                headroom_gb: h,
                growth_gb_per_day: g,
                days_to_limit: days,
            };
            (d.identity.clone(), row)
        })
        .collect()
}

/// Drives that can take `need_gb` and stay under their guardrail. A drive expected offline is a backup drive, not a place to put things.
pub fn fits(rows: &[Row], need_gb: f64) -> Vec<&Row> {
    rows.iter().filter(|r| r.headroom_gb.is_some_and(|h| h >= need_gb) && r.expected != "offline").collect()
}
