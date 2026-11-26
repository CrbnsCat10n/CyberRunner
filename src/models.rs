use chrono::{Datelike, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const LOCAL_TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";
pub const SIGN_SALT: &str = "TongjiSports";
pub const EARTH_RADIUS_M: f64 = 6_371_000.0;
pub const DEFAULT_TARGET: &str = "/msports/api/public/running/save";
pub const RUN_COUNT_TARGET: &str = "/msports/api/public/running/run/count";
pub const DEFAULT_REFERER: &str = "https://servicewechat.com/wx89b3d9ebb11efee3/29/page-frame.html";
pub const DEFAULT_BASE_URL: &str = "https://ty.tongji.edu.cn/msports";
pub const PRODUCTION_HOST: &str = "tiyu.tongji.edu.cn";
pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 26_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148 MicroMessenger/8.0.73(0x18004934) NetType/4G Language/zh_CN";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Venue {
    pub index: usize,
    pub venue_id: String,
    pub venue_name: String,
    pub campus_name: String,
    pub open: Option<bool>,
    pub polygon_lonlat: Vec<(f64, f64)>,
    pub raw: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrackPoint {
    pub latitude: f64,
    pub longitude: f64,
    pub time: String,
    pub speed: f64,
    pub altitude: f64,
    pub attribute1: i32,
    pub dist: f64,
}

pub const DEFAULT_INSET_M: f64 = 20.0;

/// Seed derived from today's local date, e.g. 20260601.
pub fn date_seed() -> u64 {
    let today = chrono::Local::now().date_naive();
    today.year() as u64 * 10000 + today.month() as u64 * 100 + today.day() as u64
}

/// Academic semester containing `date` as `(start_year, term)`.
/// Term 1 runs Aug-Jan (January belongs to the previous start year),
/// term 2 runs Feb-Jul.
pub fn semester_for_date(date: NaiveDate) -> (i32, u8) {
    match date.month() {
        8..=12 => (date.year(), 1),
        1 => (date.year() - 1, 1),
        _ => (date.year() - 1, 2),
    }
}

/// Anchored at 2025-2026 term 2 = 121; each semester adds 1.
pub fn semester_id_for(start_year: i32, term: u8) -> i32 {
    121 + (start_year - 2025) * 2 + i32::from(term) - 2
}

pub fn semester_name_for(start_year: i32, term: u8) -> String {
    format!("{}-{}学年第{}学期", start_year, start_year + 1, term)
}

pub fn current_semester() -> (i32, u8) {
    semester_for_date(chrono::Local::now().date_naive())
}

#[derive(Clone, Debug)]
pub struct ReplayConfig {
    pub login_name: String,
    pub semester_id: String,
    pub semester_name: String,
    pub sex: String,
    pub run_status: String,
    pub standard_pace: String,
    pub result_km: String,
    pub track_km: f64,
    pub duration_minutes: f64,
    pub start_time: NaiveDateTime,
    pub inset_m: f64,
    pub shift_east_m: f64,
    pub shift_north_m: f64,
    pub rotation_deg: f64,
    pub seed: u64,
    pub user_agent: Option<String>,
    pub authorization: Option<String>,
    pub referer: String,
    pub packet_seconds: usize,
}

impl Default for ReplayConfig {
    fn default() -> Self {
        let (start_year, term) = current_semester();
        Self {
            login_name: String::new(),
            semester_id: semester_id_for(start_year, term).to_string(),
            semester_name: semester_name_for(start_year, term),
            sex: "0".to_owned(),
            run_status: "0".to_owned(),
            standard_pace: "8.00".to_owned(),
            result_km: "2.00".to_owned(),
            track_km: 2.0,
            duration_minutes: 10.0,
            start_time: chrono::Local::now().naive_local(),
            inset_m: DEFAULT_INSET_M,
            shift_east_m: 0.0,
            shift_north_m: 0.0,
            rotation_deg: 0.0,
            seed: date_seed(),
            user_agent: None,
            authorization: None,
            referer: DEFAULT_REFERER.to_owned(),
            packet_seconds: 60,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GeneratedPacket {
    pub index: usize,
    pub total: usize,
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
    pub scheduled_at: NaiveDateTime,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrackPayload {
    pub center: [f64; 2],
    pub line: Vec<[f64; 2]>,
    pub point_count: usize,
    pub distance_km: f64,
    pub start_time: String,
    pub end_time: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semester_follows_date() {
        let semester = |y, m, d| semester_for_date(NaiveDate::from_ymd_opt(y, m, d).unwrap());
        assert_eq!(semester(2026, 3, 1), (2025, 2));
        assert_eq!(semester(2026, 7, 31), (2025, 2));
        assert_eq!(semester(2026, 11, 27), (2026, 1));
        assert_eq!(semester(2027, 1, 10), (2026, 1));
        assert_eq!(semester_id_for(2025, 2), 121);
        assert_eq!(semester_id_for(2026, 1), 122);
        assert_eq!(semester_name_for(2026, 1), "2026-2027学年第1学期");
    }
}
