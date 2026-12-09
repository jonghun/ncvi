use std::fmt;

use crate::descriptor::CalendarKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeUnit {
    Seconds,
    Minutes,
    Hours,
    Days,
}

impl TimeUnit {
    pub fn seconds_per_unit(self) -> f64 {
        match self {
            Self::Seconds => 1.0,
            Self::Minutes => 60.0,
            Self::Hours => 3600.0,
            Self::Days => 86_400.0,
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "s" | "sec" | "secs" | "second" | "seconds" => Some(Self::Seconds),
            "m" | "min" | "mins" | "minute" | "minutes" => Some(Self::Minutes),
            "h" | "hr" | "hrs" | "hour" | "hours" => Some(Self::Hours),
            "d" | "day" | "days" => Some(Self::Days),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CfDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl CfDateTime {
    pub const fn new(year: i32, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Self {
        Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
        }
    }

    pub fn parse_iso(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().trim_end_matches(['Z', 'z']);
        let (date_str, time_str) = match trimmed.split_once(['T', 't', ' ', '_']) {
            Some((d, t)) => (d.trim(), Some(t.trim())),
            None => (trimmed, None),
        };

        let mut d_parts = date_str.split('-');
        let year: i32 = d_parts.next()?.parse().ok()?;
        let month: u8 = d_parts.next()?.parse().ok()?;
        let day: u8 = d_parts.next()?.parse().ok()?;
        if d_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }

        let (hour, minute, second) = if let Some(t_raw) = time_str {
            let t_clean = t_raw
                .split_once(['+', '-'])
                .map_or(t_raw, |(left, _)| left)
                .trim();
            let mut t_parts = t_clean.split(':');
            let h: u8 = t_parts.next()?.parse().ok()?;
            let m: u8 = t_parts.next().map_or(Ok(0), str::parse).ok()?;
            let s_raw = t_parts.next().unwrap_or("0");
            let s_int = s_raw.split('.').next().unwrap_or("0");
            let s: u8 = s_int.parse().ok()?;
            if h > 23 || m > 59 || s > 59 {
                return None;
            }
            (h, m, s)
        } else {
            (0, 0, 0)
        };

        Some(Self::new(year, month, day, hour, minute, second))
    }

    pub fn parse_flexible(raw: &str) -> Option<Self> {
        let s = raw.trim().trim_matches('\0').trim();
        if s.is_empty() {
            return None;
        }
        if let Some(dt) = Self::parse_iso(s) {
            return Some(dt);
        }
        if s.contains('/') {
            let normalized = s.replace('/', "-");
            if let Some(dt) = Self::parse_iso(&normalized) {
                return Some(dt);
            }
        }
        if s.chars().all(|c| c.is_ascii_digit()) {
            return parse_compact_digits(s);
        }
        None
    }

    pub fn parse_numeric_coded(val: f64, fmt: &str) -> Option<Self> {
        if !val.is_finite() || val < 0.0 {
            return None;
        }
        let fl = fmt.trim().to_ascii_lowercase();
        let is_ymd_frac = fl.contains("%y%m%d.%f")
            || fl == "yyyymmdd.f"
            || fl == "yyyymmdd.%f"
            || fl == "yyyymmdd";
        if is_ymd_frac {
            let int_part = val.floor() as i64;
            let frac = (val - (int_part as f64)).clamp(0.0, 0.999_999);
            let s = format!("{int_part:08}");
            let mut dt = parse_compact_digits(&s)?;
            if frac > 1e-9 {
                let total_sec = (frac * 86_400.0).round() as u32;
                dt.hour = ((total_sec / 3600) % 24) as u8;
                dt.minute = ((total_sec % 3600) / 60) as u8;
                dt.second = (total_sec % 60) as u8;
            }
            return Some(dt);
        }
        let int_part = val.round() as i64;
        if fl == "yyyymmddhh" || (fl.contains("%y%m%d%h") && !fl.contains("%m%s") && !fl.ends_with("%m")) {
            return parse_compact_digits(&format!("{int_part:010}"));
        }
        if fl == "yyyymmddhhmm" {
            return parse_compact_digits(&format!("{int_part:012}"));
        }
        if fl == "yyyymmddhhmmss" {
            return parse_compact_digits(&format!("{int_part:014}"));
        }
        parse_compact_digits(&int_part.to_string())
    }

    pub fn is_coded_time_format(raw: &str) -> bool {
        let fl = raw.trim().to_ascii_lowercase();
        matches!(
            fl.as_str(),
            "yyyymmdd"
                | "yyyymmdd.f"
                | "yyyymmdd.%f"
                | "yyyymmddhh"
                | "yyyymmddhhmm"
                | "yyyymmddhhmmss"
                | "%y%m%d"
                | "%y%m%d.%f"
                | "%y%m%d%h"
        ) || fl.contains("%y%m%d")
    }

    pub fn format_compact(self) -> String {
        if self.second == 0 {
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}",
                self.year, self.month, self.day, self.hour, self.minute
            )
        } else {
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                self.year, self.month, self.day, self.hour, self.minute, self.second
            )
        }
    }

    // Uniform 12x31-day monotonic key so 360_day (Feb 30), noleap, and Gregorian dates compare cleanly.
    pub fn ordinal_seconds(self) -> i64 {
        let approx_days = i64::from(self.year) * 372
            + i64::from(self.month.saturating_sub(1)) * 31
            + i64::from(self.day.saturating_sub(1));
        approx_days * 86_400
            + i64::from(self.hour) * 3600
            + i64::from(self.minute) * 60
            + i64::from(self.second)
    }

    pub fn approx_days(self) -> f64 {
        f64::from(self.year) * 365.2425
            + f64::from(self.month.saturating_sub(1)) * 30.436875
            + f64::from(self.day.saturating_sub(1))
            + (f64::from(self.hour) * 3600.0
                + f64::from(self.minute) * 60.0
                + f64::from(self.second))
                / 86_400.0
    }
}

impl fmt::Display for CfDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_compact())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CfTimeSpec {
    pub unit: TimeUnit,
    pub origin: CfDateTime,
    pub calendar: CalendarKind,
}

impl CfTimeSpec {
    pub fn parse(units: &str, calendar: Option<CalendarKind>) -> Option<Self> {
        let lower = units.to_ascii_lowercase();
        let since_idx = lower.find(" since ")?;
        let unit_part = &units[..since_idx];
        let origin_part = &units[since_idx + " since ".len()..];

        let unit = TimeUnit::parse(unit_part)?;
        let origin = CfDateTime::parse_iso(origin_part)?;
        Some(Self {
            unit,
            origin,
            calendar: calendar.unwrap_or(CalendarKind::Standard),
        })
    }

    pub fn decode(self, value: f64) -> Option<CfDateTime> {
        if !value.is_finite() {
            return None;
        }
        let delta_secs = (value * self.unit.seconds_per_unit()).round() as i64;
        let origin_days = date_to_days(
            self.origin.year,
            self.origin.month,
            self.origin.day,
            self.calendar,
        )?;
        let origin_sec_of_day = i64::from(self.origin.hour) * 3600
            + i64::from(self.origin.minute) * 60
            + i64::from(self.origin.second);

        let total_secs = origin_days
            .checked_mul(86_400)?
            .checked_add(origin_sec_of_day)?
            .checked_add(delta_secs)?;

        let days = total_secs.div_euclid(86_400);
        let sec_of_day = total_secs.rem_euclid(86_400) as u32;
        let (year, month, day) = days_to_date(days, self.calendar);

        let hour = (sec_of_day / 3600) as u8;
        let minute = ((sec_of_day % 3600) / 60) as u8;
        let second = (sec_of_day % 60) as u8;

        Some(CfDateTime::new(year, month, day, hour, minute, second))
    }

    pub fn encode(self, dt: CfDateTime) -> Option<f64> {
        let origin_days = date_to_days(
            self.origin.year,
            self.origin.month,
            self.origin.day,
            self.calendar,
        )?;
        let target_days = date_to_days(dt.year, dt.month, dt.day, self.calendar)?;

        let origin_sec = i64::from(self.origin.hour) * 3600
            + i64::from(self.origin.minute) * 60
            + i64::from(self.origin.second);
        let target_sec =
            i64::from(dt.hour) * 3600 + i64::from(dt.minute) * 60 + i64::from(dt.second);

        let delta_secs = (target_days - origin_days) * 86_400 + (target_sec - origin_sec);
        Some((delta_secs as f64) / self.unit.seconds_per_unit())
    }

    pub fn encode_clamped(self, mut dt: CfDateTime) -> Option<f64> {
        if !(1..=12).contains(&dt.month) {
            return None;
        }
        let max_d = max_day_in_month(dt.year, dt.month, self.calendar);
        dt.day = dt.day.clamp(1, max_d);
        self.encode(dt)
    }
}

fn max_day_in_month(year: i32, month: u8, cal: CalendarKind) -> u8 {
    match cal {
        CalendarKind::Standard | CalendarKind::ProlepticGregorian => {
            gregorian_month_days(year, month)
        }
        CalendarKind::Noleap => NOLEAP_MONTH_DAYS[(month - 1) as usize],
        CalendarKind::AllLeap => LEAP_MONTH_DAYS[(month - 1) as usize],
        CalendarKind::Day360 => 30,
        CalendarKind::Julian => {
            if year.rem_euclid(4) == 0 {
                LEAP_MONTH_DAYS[(month - 1) as usize]
            } else {
                NOLEAP_MONTH_DAYS[(month - 1) as usize]
            }
        }
    }
}

const NOLEAP_MONTH_DAYS: [u8; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
const LEAP_MONTH_DAYS: [u8; 12] = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

fn date_to_days(year: i32, month: u8, day: u8, cal: CalendarKind) -> Option<i64> {
    if !(1..=12).contains(&month) || day == 0 {
        return None;
    }
    match cal {
        CalendarKind::Standard | CalendarKind::ProlepticGregorian => {
            let max_d = gregorian_month_days(year, month);
            if day > max_d {
                return None;
            }
            Some(gregorian_to_days(year, month, day))
        }
        CalendarKind::Noleap => {
            if day > NOLEAP_MONTH_DAYS[(month - 1) as usize] {
                return None;
            }
            let doy: i64 = NOLEAP_MONTH_DAYS[..(month - 1) as usize]
                .iter()
                .map(|&d| i64::from(d))
                .sum::<i64>()
                + i64::from(day - 1);
            Some(i64::from(year) * 365 + doy)
        }
        CalendarKind::AllLeap => {
            if day > LEAP_MONTH_DAYS[(month - 1) as usize] {
                return None;
            }
            let doy: i64 = LEAP_MONTH_DAYS[..(month - 1) as usize]
                .iter()
                .map(|&d| i64::from(d))
                .sum::<i64>()
                + i64::from(day - 1);
            Some(i64::from(year) * 366 + doy)
        }
        CalendarKind::Day360 => {
            if day > 30 {
                return None;
            }
            Some(i64::from(year) * 360 + i64::from(month - 1) * 30 + i64::from(day - 1))
        }
        CalendarKind::Julian => {
            let is_leap = year.rem_euclid(4) == 0;
            let mdays = if is_leap {
                &LEAP_MONTH_DAYS
            } else {
                &NOLEAP_MONTH_DAYS
            };
            if day > mdays[(month - 1) as usize] {
                return None;
            }
            Some(julian_to_days(year, month, day))
        }
    }
}

fn days_to_date(days: i64, cal: CalendarKind) -> (i32, u8, u8) {
    match cal {
        CalendarKind::Standard | CalendarKind::ProlepticGregorian => days_to_gregorian(days),
        CalendarKind::Noleap => {
            let year = days.div_euclid(365) as i32;
            let mut rem = days.rem_euclid(365) as u16;
            for (idx, &md) in NOLEAP_MONTH_DAYS.iter().enumerate() {
                if rem < u16::from(md) {
                    return (year, (idx + 1) as u8, (rem + 1) as u8);
                }
                rem -= u16::from(md);
            }
            (year, 12, 31)
        }
        CalendarKind::AllLeap => {
            let year = days.div_euclid(366) as i32;
            let mut rem = days.rem_euclid(366) as u16;
            for (idx, &md) in LEAP_MONTH_DAYS.iter().enumerate() {
                if rem < u16::from(md) {
                    return (year, (idx + 1) as u8, (rem + 1) as u8);
                }
                rem -= u16::from(md);
            }
            (year, 12, 31)
        }
        CalendarKind::Day360 => {
            let year = days.div_euclid(360) as i32;
            let rem = days.rem_euclid(360) as u16;
            let month = (rem / 30 + 1) as u8;
            let day = (rem % 30 + 1) as u8;
            (year, month, day)
        }
        CalendarKind::Julian => days_to_julian(days),
    }
}

fn is_gregorian_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn gregorian_month_days(year: i32, month: u8) -> u8 {
    if is_gregorian_leap(year) {
        LEAP_MONTH_DAYS[(month - 1) as usize]
    } else {
        NOLEAP_MONTH_DAYS[(month - 1) as usize]
    }
}

fn gregorian_to_days(year: i32, month: u8, day: u8) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

fn days_to_gregorian(z: i64) -> (i32, u8, u8) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + i64::from(m <= 2)) as i32;
    (year, m as u8, d as u8)
}

fn julian_to_days(year: i32, month: u8, day: u8) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(4);
    let yoe = (y - era * 4) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + doy;
    era * 1461 + (doe as i64)
}

fn days_to_julian(z: i64) -> (i32, u8, u8) {
    let era = z.div_euclid(1461);
    let doe = (z - era * 1461) as u64;
    let yoe = (doe - doe / 1460) / 365;
    let y = (yoe as i64) + era * 4;
    let doy = doe - 365 * yoe;
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + i64::from(m <= 2)) as i32;
    (year, m as u8, d as u8)
}

fn parse_compact_digits(s: &str) -> Option<CfDateTime> {
    if !matches!(s.len(), 8 | 10 | 12 | 14) {
        return None;
    }
    let year: i32 = s.get(0..4)?.parse().ok()?;
    let month: u8 = s.get(4..6)?.parse().ok()?;
    let day: u8 = s.get(6..8)?.parse().ok()?;
    let hour: u8 = s.get(8..10).map_or(Ok(0), str::parse).ok()?;
    let minute: u8 = s.get(10..12).map_or(Ok(0), str::parse).ok()?;
    let second: u8 = s.get(12..14).map_or(Ok(0), str::parse).ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    Some(CfDateTime::new(year, month, day, hour, minute, second))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_and_encodes_standard_noleap_and_360day_calendars() {
        let std_spec = CfTimeSpec::parse(
            "hours since 2024-02-28 00:00:00",
            Some(CalendarKind::Standard),
        )
        .unwrap();
        assert_eq!(
            std_spec.decode(24.0),
            Some(CfDateTime::new(2024, 2, 29, 0, 0, 0))
        );
        assert_eq!(
            std_spec.decode(48.0),
            Some(CfDateTime::new(2024, 3, 1, 0, 0, 0))
        );
        assert_eq!(
            std_spec.encode(CfDateTime::new(2024, 3, 1, 12, 0, 0)),
            Some(60.0)
        );

        let noleap = CfTimeSpec::parse(
            "days since 2024-02-28 00:00:00",
            Some(CalendarKind::Noleap),
        )
        .unwrap();
        assert_eq!(
            noleap.decode(1.0),
            Some(CfDateTime::new(2024, 3, 1, 0, 0, 0))
        );
        assert_eq!(
            noleap.encode(CfDateTime::new(2025, 2, 28, 0, 0, 0)),
            Some(365.0)
        );

        let d360 = CfTimeSpec::parse(
            "days since 2026-02-28 00:00:00",
            Some(CalendarKind::Day360),
        )
        .unwrap();
        assert_eq!(
            d360.decode(2.0),
            Some(CfDateTime::new(2026, 2, 30, 0, 0, 0))
        );
        assert_eq!(
            d360.decode(3.0),
            Some(CfDateTime::new(2026, 3, 1, 0, 0, 0))
        );
        assert_eq!(
            d360.encode(CfDateTime::new(2027, 2, 28, 0, 0, 0)),
            Some(360.0)
        );
    }

    #[test]
    fn parses_iso_variants() {
        assert_eq!(
            CfDateTime::parse_iso("2026-07-01T09:00"),
            Some(CfDateTime::new(2026, 7, 1, 9, 0, 0))
        );
        assert_eq!(
            CfDateTime::parse_iso("2026-07-01 09:30:15Z"),
            Some(CfDateTime::new(2026, 7, 1, 9, 30, 15))
        );
        assert_eq!(
            CfDateTime::parse_iso("2026-07-01"),
            Some(CfDateTime::new(2026, 7, 1, 0, 0, 0))
        );
        assert_eq!(
            CfDateTime::parse_iso("2026-09-27T21:00:00+0900"),
            Some(CfDateTime::new(2026, 9, 27, 21, 0, 0))
        );
        assert_eq!(
            CfDateTime::parse_flexible("2026/07/01 18:00"),
            Some(CfDateTime::new(2026, 7, 1, 18, 0, 0))
        );
        assert_eq!(
            CfDateTime::parse_flexible("202607011230"),
            Some(CfDateTime::new(2026, 7, 1, 12, 30, 0))
        );
        assert_eq!(
            CfDateTime::parse_numeric_coded(20260701.5, "day as %Y%m%d.%f"),
            Some(CfDateTime::new(2026, 7, 1, 12, 0, 0))
        );
        assert_eq!(
            CfDateTime::parse_numeric_coded(2026070106.0, "yyyymmddhh"),
            Some(CfDateTime::new(2026, 7, 1, 6, 0, 0))
        );
    }

    #[test]
    fn date_only_query_lands_on_requested_day_for_cmip6_noon_daily_series() {
        use crate::descriptor::LogicalAxis;
        use crate::storage::CoordAxis;

        let cf_ax = CoordAxis {
            name: "time".to_string(),
            logical: LogicalAxis::T,
            len: 4,
            values: vec![0.5, 1.5, 2.5, 3.5],
            labels: None,
            dates: None,
            units: Some("days since 2050-07-13 00:00:00".to_string()),
            positive: None,
            calendar: Some(CalendarKind::Standard),
        };
        let idx = cf_ax.nearest_index_for_query("2050-07-15").unwrap();
        assert_eq!(idx, 2);
        assert_eq!(cf_ax.format_time_at(idx).as_deref(), Some("2050-07-15 12:00"));

        let dates = vec![
            CfDateTime::new(2050, 7, 13, 12, 0, 0),
            CfDateTime::new(2050, 7, 14, 12, 0, 0),
            CfDateTime::new(2050, 7, 15, 12, 0, 0),
            CfDateTime::new(2050, 7, 16, 12, 0, 0),
        ];
        let unified_ax = CoordAxis {
            name: "time".to_string(),
            logical: LogicalAxis::T,
            len: 4,
            values: dates.iter().map(|d| d.approx_days()).collect(),
            labels: None,
            dates: Some(dates),
            units: Some("unified calendar date".to_string()),
            positive: None,
            calendar: None,
        };
        let idx2 = unified_ax.nearest_index_for_query("2050-07-15").unwrap();
        assert_eq!(idx2, 2);
        assert_eq!(
            unified_ax.format_time_at(idx2).as_deref(),
            Some("2050-07-15 12:00")
        );
    }
}
