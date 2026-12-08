use crate::PanoptoError;
use chrono::{DateTime, NaiveDate};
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

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct Delivery {
    session_name: String,
    session_group_long_name: String,
    session_start_time: Option<String>,
    duration: f64,
    podcast_streams: Vec<Stream>,
    streams: Vec<Stream>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct Stream {
    stream_url: Option<String>,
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
        return Some(DateTime::from_timestamp_millis(ms)?.date_naive());
    }
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.date_naive())
        .ok()
        .or_else(|| s.get(..10).and_then(|d| d.parse().ok()))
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
        title: d.session_name,
        course: d.session_group_long_name,
        date: d.session_start_time.as_deref().and_then(parse_date),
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
    fn ms_date_parsed() {
        let i = parse_delivery_info(PODCAST).unwrap();
        assert_eq!(i.date, NaiveDate::from_ymd_opt(2025, 11, 3));
    }
}
