use crate::{DeliveryInfo, LectureRef, PanoptoError, Session, parse_delivery_info};
use reqwest::{StatusCode, header, redirect::Policy};
use std::time::Duration;

pub struct Client {
    http: Option<reqwest::Client>,
    session: Session,
}

fn is_denied(r: &reqwest::Response) -> bool {
    r.status().is_redirection()
        || matches!(r.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
}

fn same_host(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

impl Client {
    pub fn new(session: Session) -> Self {
        let http = reqwest::Client::builder()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .or_else(|_| reqwest::Client::builder().redirect(Policy::none()).build())
            .ok();
        Self { http, session }
    }

    fn http(&self) -> Result<&reqwest::Client, PanoptoError> {
        self.http
            .as_ref()
            .ok_or_else(|| PanoptoError::Api("HTTP client unavailable".into()))
    }

    pub async fn delivery_info(&self, r: &LectureRef) -> Result<DeliveryInfo, PanoptoError> {
        // Never send session cookies to a host other than the one they were issued for.
        if !same_host(&r.host, &self.session.host) {
            return Err(PanoptoError::NotAuthorized);
        }
        let resp = self
            .http()?
            .post(format!("{}/Panopto/Pages/Viewer/DeliveryInfo.aspx", r.host))
            .header(header::COOKIE, self.session.cookie_header())
            .form(&[
                ("deliveryId", r.delivery_id.as_str()),
                ("responseType", "json"),
                ("isEmbed", "false"),
                ("isKollectiveAgentInstalled", "false"),
            ])
            .send()
            .await?;
        if is_denied(&resp) {
            return Err(PanoptoError::NotAuthorized);
        }
        if !resp.status().is_success() {
            return Err(PanoptoError::Api(format!("HTTP {}", resp.status())));
        }
        let body = resp.text().await?;
        // An HTML login page instead of JSON means we are signed out.
        if serde_json::from_str::<serde_json::Value>(&body).is_err() {
            return Err(PanoptoError::NotAuthorized);
        }
        match parse_delivery_info(&body) {
            Err(PanoptoError::Api(_)) if !self.session.has_auth_cookie() => {
                Err(PanoptoError::NotAuthorized)
            }
            other => other,
        }
    }

    /// Best-effort hint only: `delivery_info` at job start is the authoritative check.
    /// `Ok(false)` means signed out; server errors are `Err`, not "signed out".
    pub async fn check_session(&self) -> Result<bool, PanoptoError> {
        if !self.session.has_auth_cookie() {
            return Ok(false);
        }
        let resp = self
            .http()?
            .get(format!("{}/Panopto/Pages/Home.aspx", self.session.host))
            .header(header::COOKIE, self.session.cookie_header())
            .send()
            .await?;
        if is_denied(&resp) {
            return Ok(false);
        }
        if !resp.status().is_success() {
            return Err(PanoptoError::Api(format!("HTTP {}", resp.status())));
        }
        let body = resp.text().await?;
        Ok(!(body.contains("Auth/Login.aspx") || body.contains("loginControl")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StoredCookie;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn serve(response: &'static str) -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let _ = s.read(&mut buf).await;
                let _ = s.write_all(response.as_bytes()).await;
            }
        });
        format!("http://{addr}")
    }

    fn client(host: &str) -> Client {
        let c = StoredCookie {
            name: crate::AUTH_COOKIE.into(),
            value: "v".into(),
            domain: "d".into(),
            path: "/".into(),
            secure: true,
            expires: None,
        };
        Client::new(Session {
            host: host.into(),
            cookies: vec![c],
        })
    }

    fn anon(host: &str) -> Client {
        Client::new(Session {
            host: host.into(),
            cookies: vec![],
        })
    }

    fn http(status: &str, extra: &str, body: &str) -> &'static str {
        Box::leak(
            format!("HTTP/1.1 {status}\r\n{extra}Connection: close\r\n\r\n{body}").into_boxed_str(),
        )
    }

    async fn info_err(resp: &'static str) -> PanoptoError {
        let host = serve(resp).await;
        client(&host).delivery_info(&lref(&host)).await.unwrap_err()
    }

    fn lref(host: &str) -> LectureRef {
        LectureRef {
            host: host.into(),
            delivery_id: "0a1b2c3d-1111-2222-3333-444455556666".into(),
        }
    }

    #[tokio::test]
    async fn login_redirect_is_not_authorized() {
        let host = serve(
            "HTTP/1.1 302 Found\r\nLocation: /Panopto/Pages/Auth/Login.aspx\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await;
        let r = client(&host).delivery_info(&lref(&host)).await;
        assert!(matches!(r, Err(PanoptoError::NotAuthorized)));
    }

    #[tokio::test]
    async fn delivery_info_parses_ok_response() {
        let host = serve(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{\"Delivery\":{\"SessionName\":\"T\",\"Duration\":1.5,\"Streams\":[{\"StreamUrl\":\"https://e.test/m.m3u8\"}]}}",
        )
        .await;
        let i = client(&host).delivery_info(&lref(&host)).await.unwrap();
        assert_eq!(i.audio_url, "https://e.test/m.m3u8");
    }

    #[tokio::test]
    async fn host_mismatch_makes_no_request() {
        let host = serve(http("200 OK", "", "{}")).await;
        // Mismatched ref host points at a closed port; an attempted request would be Http error.
        let other = LectureRef {
            host: "https://127.0.0.1:1".into(),
            ..lref(&host)
        };
        let r = client(&host).delivery_info(&other).await;
        assert!(matches!(r, Err(PanoptoError::NotAuthorized)));
    }

    #[tokio::test]
    async fn any_redirect_is_not_authorized() {
        let e = info_err(http(
            "302 Found",
            "Location: https://sso.example.test/login\r\n",
            "",
        ))
        .await;
        assert!(matches!(e, PanoptoError::NotAuthorized));
    }

    #[tokio::test]
    async fn status_401_and_403_are_not_authorized() {
        assert!(matches!(
            info_err(http("401 Unauthorized", "", "")).await,
            PanoptoError::NotAuthorized
        ));
        assert!(matches!(
            info_err(http("403 Forbidden", "", "")).await,
            PanoptoError::NotAuthorized
        ));
    }

    #[tokio::test]
    async fn html_body_is_not_authorized() {
        let e = info_err(http("200 OK", "", "<html>Sign in</html>")).await;
        assert!(matches!(e, PanoptoError::NotAuthorized));
    }

    #[tokio::test]
    async fn error_body_without_auth_cookie_is_not_authorized() {
        let host = serve(http(
            "200 OK",
            "",
            r#"{"ErrorCode": 7, "ErrorMessage": "Boom"}"#,
        ))
        .await;
        let e = anon(&host).delivery_info(&lref(&host)).await.unwrap_err();
        assert!(matches!(e, PanoptoError::NotAuthorized));
        let e = client(&host).delivery_info(&lref(&host)).await.unwrap_err();
        assert!(matches!(e, PanoptoError::Api(_)));
    }

    #[tokio::test]
    async fn check_session_cases() {
        let h = serve(http("302 Found", "Location: /x\r\n", "")).await;
        assert!(!client(&h).check_session().await.unwrap());
        let h = serve(http(
            "200 OK",
            "",
            "<form action=\"/Panopto/Pages/Auth/Login.aspx\">",
        ))
        .await;
        assert!(!client(&h).check_session().await.unwrap());
        let h = serve(http("200 OK", "", "<html>Home</html>")).await;
        assert!(client(&h).check_session().await.unwrap());
        assert!(!anon(&h).check_session().await.unwrap());
        let h = serve(http("503 Service Unavailable", "", "")).await;
        assert!(matches!(
            client(&h).check_session().await,
            Err(PanoptoError::Api(_))
        ));
    }
}
