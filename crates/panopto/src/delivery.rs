use crate::PanoptoError;
use chrono::{DateTime, Local, NaiveDate};
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryInfo {
    pub title: String,
    pub course: String,
    pub date: Option<NaiveDate>,
    pub duration_secs: f64,
    pub audio_url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Envelope {
    delivery: Option<Delivery>,
    error_code: Option<i64>,
    error_message: Option<String>,
}

/// Panopto sends explicit `null`s and, across tenants, differently typed metadata; treat a null
/// or unexpected type like a missing field so cosmetic metadata never fails a job.
fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + serde::de::DeserializeOwned,
{
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// Seconds between 1601-01-01 (the epoch of Panopto's numeric start times) and 1970-01-01.
const SECS_1601_TO_1970: f64 = 11_644_473_600.0;

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct Delivery {
    #[serde(deserialize_with = "lenient")]
    session_name: String,
    #[serde(deserialize_with = "lenient")]
    session_group_long_name: String,
    session_start_time: serde_json::Value,
    #[serde(deserialize_with = "lenient")]
    duration: f64,
    #[serde(deserialize_with = "lenient")]
    podcast_streams: Vec<Stream>,
    #[serde(deserialize_with = "lenient")]
    streams: Vec<Stream>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct Stream {
    stream_url: Option<String>,
}

fn or_default(s: String, fallback: &str) -> String {
    if s.trim().is_empty() {
        fallback.to_string()
    } else {
        s
    }
}

fn first_url(s: &[Stream]) -> Option<String> {
    s.iter()
        .filter_map(|s| s.stream_url.as_deref())
        .find(|u| !u.is_empty())
        .map(str::to_string)
}

fn parse_date(s: &str) -> Option<NaiveDate> {
    if let Some(ms) = s.strip_prefix("/Date(").and_then(|r| r.strip_suffix(")/")) {
        // May carry a timezone offset suffix like +0000.
        let end = ms
            .char_indices()
            .skip(1)
            .find(|(_, c)| *c == '+' || *c == '-')
            .map_or(ms.len(), |(i, _)| i);
        let ms: i64 = ms[..end].parse().ok()?;
        return Some(DateTime::from_timestamp_millis(ms)?.with_timezone(&Local).date_naive());
    }
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Local).date_naive())
        .ok()
        .or_else(|| s.get(..10).and_then(|d| d.parse().ok()))
}

/// Start time arrives either as a date string or as seconds since 1601-01-01.
fn start_date(v: &serde_json::Value) -> Option<NaiveDate> {
    match v {
        serde_json::Value::String(s) => parse_date(s),
        serde_json::Value::Number(n) => {
            let unix = n.as_f64()? - SECS_1601_TO_1970;
            Some(DateTime::from_timestamp(unix as i64, 0)?.with_timezone(&Local).date_naive())
        }
        _ => None,
    }
}

pub fn parse_delivery_info(json: &str) -> Result<DeliveryInfo, PanoptoError> {
    let env: Envelope = serde_json::from_str(json)?;
    let Some(d) = env.delivery else {
        let msg = env.error_message.unwrap_or_default();
        let unauthorized = env.error_code == Some(1)
            || msg.to_ascii_lowercase().contains("unauthorized")
            || msg.to_ascii_lowercase().contains("not authorized");
        return Err(if unauthorized {
            PanoptoError::NotAuthorized
        } else {
            PanoptoError::Api(msg)
        });
    };
    let audio_url = first_url(&d.podcast_streams)
        .or_else(|| first_url(&d.streams))
        .ok_or(PanoptoError::NoStream)?;
    Ok(DeliveryInfo {
        title: or_default(d.session_name, "Untitled lecture"),
        course: or_default(d.session_group_long_name, "Unsorted"),
        date: start_date(&d.session_start_time),
        duration_secs: d.duration,
        audio_url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PODCAST: &str = include_str!("../tests/fixtures/delivery_podcast.json");
    const VIDEO: &str = include_str!("../tests/fixtures/delivery_video_only.json");
    const ERR: &str = include_str!("../tests/fixtures/delivery_error.json");

    #[test]
    fn podcast_stream_preferred() {
        let i = parse_delivery_info(PODCAST).unwrap();
        assert_eq!(i.audio_url, "https://example.test/podcast.m3u8");
        assert_eq!(i.title, "Week 5: Hashing");
        assert_eq!(i.course, "CSC2024 Algorithms");
        assert_eq!(i.duration_secs, 3012.5);
    }

    #[test]
    fn falls_back_to_video_stream() {
        let i = parse_delivery_info(VIDEO).unwrap();
        assert_eq!(i.audio_url, "https://example.test/master.m3u8");
        assert_eq!(i.date, NaiveDate::from_ymd_opt(2025, 11, 10));
    }

    #[test]
    fn no_streams_is_error() {
        let j = r#"{"Delivery": {"SessionName": "x", "Duration": 1.0}}"#;
        assert!(matches!(
            parse_delivery_info(j),
            Err(PanoptoError::NoStream)
        ));
    }

    #[test]
    fn error_body_is_not_authorized() {
        assert!(matches!(
            parse_delivery_info(ERR),
            Err(PanoptoError::NotAuthorized)
        ));
        let other = r#"{"ErrorCode": 7, "ErrorMessage": "Boom"}"#;
        assert!(matches!(parse_delivery_info(other), Err(PanoptoError::Api(m)) if m == "Boom"));
    }

    #[test]
    fn null_fields_get_defaults() {
        let j = r#"{"Delivery": {"SessionName": null, "SessionGroupLongName": null,
            "Duration": null, "SessionStartTime": null, "PodcastStreams": null,
            "Streams": [{"StreamUrl": "https://e.test/m.m3u8"}, {"StreamUrl": null}]}}"#;
        let i = parse_delivery_info(j).unwrap();
        assert_eq!(i.title, "Untitled lecture");
        assert_eq!(i.course, "Unsorted");
        assert_eq!(i.duration_secs, 0.0);
        assert_eq!(i.date, None);
        assert_eq!(i.audio_url, "https://e.test/m.m3u8");
        let none = r#"{"Delivery": {"Streams": null, "PodcastStreams": null}}"#;
        assert!(matches!(
            parse_delivery_info(none),
            Err(PanoptoError::NoStream)
        ));
    }

    #[test]
    fn numeric_start_time_is_seconds_since_1601() {
        // Shape seen live on recap.cloud.panopto.eu (Newcastle).
        let j = r#"{"Delivery": {"SessionName": "L1", "SessionStartTime": 13436271301.204063,
            "Streams": [{"StreamUrl": "https://e.test/m.m3u8"}]}}"#;
        let i = parse_delivery_info(j).unwrap();
        assert_eq!(i.date, NaiveDate::from_ymd_opt(2026, 10, 12));
    }

    #[test]
    fn oddly_typed_metadata_does_not_fail_the_job() {
        let j = r#"{"Delivery": {"SessionName": 42, "SessionGroupLongName": {"x": 1},
            "Duration": "3600", "SessionStartTime": true,
            "Streams": [{"StreamUrl": "https://e.test/m.m3u8"}]}}"#;
        let i = parse_delivery_info(j).unwrap();
        assert_eq!(i.title, "Untitled lecture");
        assert_eq!(i.course, "Unsorted");
        assert_eq!(i.duration_secs, 0.0);
        assert_eq!(i.date, None);
        assert_eq!(i.audio_url, "https://e.test/m.m3u8");
    }

    #[test]
    fn ms_date_parsed() {
        let i = parse_delivery_info(PODCAST).unwrap();
        assert_eq!(i.date, NaiveDate::from_ymd_opt(2025, 11, 3));
    }
}
