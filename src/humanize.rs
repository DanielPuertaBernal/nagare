//! Human-readable sizes, speeds and durations shared by the CLI and TUI.

pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub fn speed(bytes_per_sec: Option<f64>) -> String {
    match bytes_per_sec {
        Some(s) if s.is_finite() && s > 0.0 => format!("{}/s", bytes(s as u64)),
        _ => "--".into(),
    }
}

/// `m:ss` or `h:mm:ss`.
pub fn duration(seconds: Option<u64>) -> String {
    match seconds {
        Some(s) if s >= 3600 => format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60),
        Some(s) => format!("{}:{:02}", s / 60, s % 60),
        None => "--:--".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_values() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(1536), "1.5 KiB");
        assert_eq!(bytes(10 * 1024 * 1024), "10.0 MiB");
        assert_eq!(speed(Some(2048.0)), "2.0 KiB/s");
        assert_eq!(speed(None), "--");
        assert_eq!(speed(Some(f64::NAN)), "--");
        assert_eq!(duration(Some(75)), "1:15");
        assert_eq!(duration(Some(3725)), "1:02:05");
        assert_eq!(duration(None), "--:--");
    }
}
