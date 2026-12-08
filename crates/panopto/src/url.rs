use crate::PanoptoError;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LectureRef {
    /// Scheme + host (+ port), no trailing slash.
    pub host: String,
    /// Lowercase GUID.
    pub delivery_id: String,
}

fn is_guid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

pub fn parse_lecture_url(url: &str) -> Result<LectureRef, PanoptoError> {
    let bad = || PanoptoError::BadUrl(url.to_string());
    let u = Url::parse(url.trim()).map_err(|_| bad())?;
    if u.scheme() != "https" {
        return Err(bad());
    }
    let path = u.path().to_ascii_lowercase();
    if !(path.ends_with("/pages/viewer.aspx") || path.ends_with("/pages/embed.aspx")) {
        return Err(bad());
    }
    let id = u
        .query_pairs()
        .find(|(k, _)| k == "id")
        .map(|(_, v)| v.to_ascii_lowercase())
        .filter(|v| is_guid(v))
        .ok_or_else(bad)?;
    let host = u.host_str().ok_or_else(bad)?;
    let host = match u.port() {
        Some(p) => format!("{}://{host}:{p}", u.scheme()),
        None => format!("{}://{host}", u.scheme()),
    };
    Ok(LectureRef {
        host,
        delivery_id: id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0a1b2c3d-1111-2222-3333-444455556666";

    #[test]
    fn parses_viewer_url() {
        let r = parse_lecture_url(&format!(
            "https://newcastle.cloud.panopto.eu/Panopto/Pages/Viewer.aspx?id={}",
            ID.to_uppercase()
        ))
        .unwrap();
        assert_eq!(r.host, "https://newcastle.cloud.panopto.eu");
        assert_eq!(r.delivery_id, ID);
    }

    #[test]
    fn parses_embed_url_with_extra_params() {
        let r = parse_lecture_url(&format!(
            "https://x.panopto.eu/Panopto/Pages/Embed.aspx?tid={ID}&id={ID}&autoplay=false#t=5"
        ))
        .unwrap();
        assert_eq!(r.host, "https://x.panopto.eu");
        assert_eq!(r.delivery_id, ID);
    }

    #[test]
    fn rejects_non_guid() {
        let u = "https://x.panopto.eu/Panopto/Pages/Viewer.aspx?id=notaguid";
        assert!(matches!(parse_lecture_url(u), Err(PanoptoError::BadUrl(_))));
    }

    #[test]
    fn rejects_http_scheme() {
        let u = format!("http://x.panopto.eu/Panopto/Pages/Viewer.aspx?id={ID}");
        assert!(matches!(
            parse_lecture_url(&u),
            Err(PanoptoError::BadUrl(_))
        ));
    }

    #[test]
    fn rejects_other_paths() {
        let u = format!("https://x.panopto.eu/Panopto/Pages/Home.aspx?id={ID}");
        assert!(matches!(
            parse_lecture_url(&u),
            Err(PanoptoError::BadUrl(_))
        ));
    }
}
