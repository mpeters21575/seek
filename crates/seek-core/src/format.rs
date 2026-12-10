//! Human-readable sizes and dates, matching the design ("214 KB", "Today, 09:12").

use chrono::{DateTime, Datelike, Local, TimeZone};

pub fn size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} bytes")
    } else if b < KB * KB {
        format!("{} KB", (b / KB).round() as u64)
    } else if b < KB * KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else {
        format!("{:.1} GB", b / (KB * KB * KB))
    }
}

pub fn items(n: usize) -> String {
    format!("{} {}", thousands(n), if n == 1 { "item" } else { "items" })
}

pub fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn modified(unix: i64) -> String {
    modified_at(unix, Local::now())
}

pub fn modified_at(unix: i64, now: DateTime<Local>) -> String {
    let Some(t) = Local.timestamp_opt(unix, 0).single() else { return "—".into() };
    if unix <= 0 {
        return "—".into();
    }
    let today = now.date_naive();
    let day = t.date_naive();
    if day == today {
        format!("Today, {}", t.format("%H:%M"))
    } else if today.pred_opt() == Some(day) {
        format!("Yesterday, {}", t.format("%H:%M"))
    } else {
        format!("{} {} {}", day.day(), t.format("%b"), day.year())
    }
}

/// Unix time of local midnight yesterday: the start of the "Recent" scope.
pub fn start_of_yesterday() -> i64 {
    let now = Local::now();
    let y = now.date_naive().pred_opt().unwrap_or(now.date_naive());
    y.and_hms_opt(0, 0, 0)
        .and_then(|d| Local.from_local_datetime(&d).earliest())
        .map(|d| d.timestamp())
        .unwrap_or(now.timestamp() - 2 * 86_400)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size(500), "500 bytes");
        assert_eq!(size(214 * 1024), "214 KB");
        assert_eq!(size(1_258_291), "1.2 MB");
        assert_eq!(thousands(1204), "1,204");
        assert_eq!(items(48), "48 items");
    }

    #[test]
    fn dates() {
        let now = Local.with_ymd_and_hms(2026, 12, 10, 12, 0, 0).unwrap();
        let t = Local.with_ymd_and_hms(2026, 12, 10, 9, 12, 0).unwrap().timestamp();
        assert_eq!(modified_at(t, now), "Today, 09:12");
        let t = Local.with_ymd_and_hms(2026, 12, 3, 9, 12, 0).unwrap().timestamp();
        assert_eq!(modified_at(t, now), "3 Dec 2026");
        let t = Local.with_ymd_and_hms(2026, 12, 9, 22, 1, 0).unwrap().timestamp();
        assert_eq!(modified_at(t, now), "Yesterday, 22:01");
    }
}
