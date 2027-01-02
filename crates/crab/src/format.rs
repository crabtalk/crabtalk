//! How `crab` writes numbers for a person to read.

use crabtalk_sdk::system::meta;
use serde_json::Value;

/// `4,865`, then `3.8M`, `1.2B` from a million up.
pub fn count(n: u64) -> String {
    match n {
        0..1_000_000 => {
            let digits = n.to_string();
            let mut out = String::new();
            for (i, c) in digits.chars().enumerate() {
                if i > 0 && (digits.len() - i).is_multiple_of(3) {
                    out.push(',');
                }
                out.push(c);
            }
            out
        }
        1_000_000..1_000_000_000 => format!("{:.1}M", n as f64 / 1e6),
        1_000_000_000..1_000_000_000_000 => format!("{:.1}B", n as f64 / 1e9),
        _ => format!("{:.1}T", n as f64 / 1e12),
    }
}

/// MiB-microseconds of memory held, as GB-hours: `12.5 GB-h`.
pub fn gb_hours(held: u64) -> String {
    format!("{:.1} GB-h", held as f64 / meta::GB_HOUR as f64)
}

/// USD micros: to the cent from a cent up, `$2.41`; below a cent, to two
/// significant digits, `$0.0013`.
pub fn usd(micros: f64) -> String {
    let dollars = micros / 1e6;
    if micros == 0.0 || micros.abs() >= 10_000.0 {
        return format!("${dollars:.2}");
    }
    let places = (1 - dollars.abs().log10().floor() as i32).max(2) as usize;
    format!("${dollars:.places$}")
}

/// A share of a whole in whole percents, `<1%` between none and one.
pub fn percent(share: f64) -> String {
    match share {
        s if s > 0.0 && s < 0.01 => "<1%".to_owned(),
        s => format!("{}%", (s * 100.0).round()),
    }
}

/// Days since the Unix epoch, or epoch seconds, as `2026-10-18`.
pub fn day(day: i64) -> String {
    date(day * 86_400)
}

pub fn date(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map_or_else(|| secs.to_string(), |at| at.format("%Y-%m-%d").to_string())
}

/// Seconds as whole days from two up, else minutes: `7 days`, `30 minutes`.
pub fn lasts(secs: i64) -> String {
    match secs / 86_400 {
        days @ 2.. => format!("{days} days"),
        _ => format!("{} minutes", secs / 60),
    }
}

/// Epoch milliseconds as `2026-10-18 14:00 UTC`.
pub fn instant(ms: u64) -> String {
    chrono::DateTime::from_timestamp_millis(ms as i64).map_or_else(
        || ms.to_string(),
        |at| at.format("%Y-%m-%d %H:%M UTC").to_string(),
    )
}

/// Epoch milliseconds as `2026-10-18T14:00:00.123Z`, which [`moment`] reads.
pub fn exact(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map_or_else(
        || ms.to_string(),
        |at| at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    )
}

pub fn moment(text: &str) -> Result<i64, String> {
    if let Ok(at) = chrono::DateTime::parse_from_rfc3339(text) {
        return Ok(at.timestamp_millis());
    }
    ["%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M:%S"]
        .iter()
        .find_map(|format| chrono::NaiveDateTime::parse_from_str(text, format).ok())
        .map(|at| at.and_utc().timestamp_millis())
        .ok_or_else(|| "use 2026-12-29 14:45, in UTC, or RFC 3339".to_owned())
}

/// A JSON Schema's type for terminal output.
pub fn schema(schema: &Value) -> String {
    for key in ["anyOf", "oneOf"] {
        if let Some(variants) = schema[key].as_array() {
            return variants
                .iter()
                .map(self::schema)
                .collect::<Vec<_>>()
                .join(" | ");
        }
    }
    if let Some(types) = schema["type"].as_array() {
        return types
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" | ");
    }
    match schema["type"].as_str() {
        Some("array") => format!("array<{}>", self::schema(&schema["items"])),
        Some("object") if schema["additionalProperties"].is_object() => {
            format!(
                "map<string, {}>",
                self::schema(&schema["additionalProperties"])
            )
        }
        Some(kind) => schema["title"].as_str().unwrap_or(kind).to_owned(),
        None => "any".to_owned(),
    }
}
