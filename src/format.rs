//! Turning numbers and dates into short, readable text.

/// "1 mod", "3 mods".
pub fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// 950 → "950", 12_345 → "12.3K", 1_200_000 → "1.2M".
pub fn count(n: u64) -> String {
    let (value, suffix) = match n {
        0..1_000 => return n.to_string(),
        1_000..1_000_000 => (n as f64 / 1e3, "K"),
        _ => (n as f64 / 1e6, "M"),
    };
    let text = if value < 100.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.0}")
    };
    format!("{}{suffix}", text.trim_end_matches(".0"))
}

/// 386_850 → "378 KB", 45_000_000 → "42.9 MB".
pub fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.0} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

/// "today", "3 days ago", "2 months ago"… from an ISO 8601 timestamp.
pub fn time_ago(iso: &str) -> String {
    let then = js_sys::Date::parse(iso);
    if then.is_nan() {
        return String::new();
    }
    let days = ((js_sys::Date::now() - then) / 86_400_000.0)
        .floor()
        .max(0.0) as u64;
    match days {
        0 => "today".to_owned(),
        1 => "yesterday".to_owned(),
        2..=30 => format!("{days} days ago"),
        31..=364 => match days / 30 {
            1 => "a month ago".to_owned(),
            months => format!("{months} months ago"),
        },
        _ => match days / 365 {
            1 => "a year ago".to_owned(),
            years => format!("{years} years ago"),
        },
    }
}

/// "2025-09-05T…" → "Sep 5, 2025".
pub fn date(iso: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let part = |range: std::ops::Range<usize>| iso.get(range).and_then(|s| s.parse::<usize>().ok());
    match (part(0..4), part(5..7), part(8..10)) {
        (Some(year), Some(month @ 1..=12), Some(day)) => {
            format!("{} {day}, {year}", MONTHS[month - 1])
        }
        _ => iso.to_owned(),
    }
}
