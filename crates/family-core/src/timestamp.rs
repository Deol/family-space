use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};

#[derive(Debug, Default)]
pub struct Timestamp {
    pub seconds: Option<i64>,
    pub nanos: Option<i64>,
    pub precision: &'static str,
    pub offset_min: Option<i64>,
}

impl Timestamp {
    fn partial(precision: &'static str) -> Self {
        Self {
            precision,
            ..Self::default()
        }
    }
    fn exact(t: DateTime<Utc>, precision: &'static str, offset_min: i64) -> Self {
        Self {
            seconds: Some(t.timestamp()),
            nanos: Some(t.timestamp_subsec_nanos().into()),
            precision,
            offset_min: Some(offset_min),
        }
    }
}

/// Calendar-only strings and local wall clocks deliberately have no implicit UTC instant.
pub fn parse(raw: Option<&str>) -> Timestamp {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Timestamp::partial("unknown");
    };
    if (s.len() == 8 && NaiveDate::parse_from_str(s, "%Y%m%d").is_ok())
        || NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
    {
        return Timestamp::partial("day");
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        let p = if s.contains('.') {
            "fraction"
        } else {
            "second"
        };
        return Timestamp::exact(
            t.with_timezone(&Utc),
            p,
            (t.offset().local_minus_utc() / 60).into(),
        );
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M",
    ] {
        if NaiveDateTime::parse_from_str(s, fmt).is_ok() {
            return Timestamp::partial("local");
        }
    }
    if let Ok(v) = s.parse::<i64>() {
        let n = s.trim_start_matches('-').len();
        let (scale, precision) = match n {
            10 => (1, "second"),
            13 => (1_000, "millisecond"),
            16 => (1_000_000, "microsecond"),
            19 => (1_000_000_000, "nanosecond"),
            _ => return Timestamp::partial("unparsed"),
        };
        let nanos = (v.rem_euclid(scale) * (1_000_000_000 / scale)) as u32;
        if let Some(t) = DateTime::from_timestamp(v.div_euclid(scale), nanos) {
            return Timestamp::exact(t, precision, 0);
        }
    }
    Timestamp::partial("unparsed")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clocks_are_not_interchangeable() {
        let a = parse(Some("2025-01-01T00:00:00.123456789+08:00"));
        assert_eq!(
            (a.seconds, a.nanos, a.offset_min),
            (Some(1735660800), Some(123456789), Some(480))
        );
        let b = parse(Some("1735660800123"));
        assert_eq!((b.seconds, b.nanos), (a.seconds, Some(123000000)));
        for (s, p) in [
            ("20240229", "day"),
            ("2024-02-29", "day"),
            ("2026-01-02 12:34:56", "local"),
            ("2025-02-29", "unparsed"),
            ("今天", "unparsed"),
            ("", "unknown"),
        ] {
            let t = parse(Some(s));
            assert_eq!(t.precision, p);
            assert_eq!(t.seconds, None);
        }
    }
}
