use crate::{DeliveryInfo, LectureRef, PanoptoError, Session, parse_delivery_info};
use reqwest::{StatusCode, header, redirect::Policy};

pub struct Client {
    http: reqwest::Client,
    session: Session,
}

fn is_login_redirect(r: &reqwest::Response) -> bool {
    r.status().is_redirection()
        && r.headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|l| l.to_ascii_lowercase().contains("login.aspx"))
}

fn is_denied(r: &reqwest::Response) -> bool {
    matches!(r.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) || is_login_redirect(r)
}

impl Client {
    pub fn new(session: Session) -> Self {
        let http = reqwest::Client::builder()
            .redirect(Policy::none())
            .build()
            .unwrap_or_default();
        Self { http, session }
    }

    pub async fn delivery_info(&self, r: &LectureRef) -> Result<DeliveryInfo, PanoptoError> {
        let resp = self
            .http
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
        parse_delivery_info(&resp.text().await?)
    }

    /// True when the stored cookies still get past the login redirect.
    pub async fn check_session(&self) -> Result<bool, PanoptoError> {
        if !self.session.has_auth_cookie() {
            return Ok(false);
        }
        let resp = self
            .http
            .get(format!("{}/Panopto/Pages/Home.aspx", self.session.host))
            .header(header::COOKIE, self.session.cookie_header())
            .send()
            .await?;
        Ok(!is_denied(&resp) && resp.status().is_success())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn serve(response: &'static str) -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else { break };
                let mut buf = vec![0u8; 4096];
                let _ = s.read(&mut buf).await;
                let _ = s.write_all(response.as_bytes()).await;
            }
        });
        format!("http://{addr}")
    }

    fn client(host: &str) -> Client {
        Client::new(Session { host: host.into(), cookies: vec![] })
    }

    fn lref(host: &str) -> LectureRef {
        LectureRef { host: host.into(), delivery_id: "0a1b2c3d-1111-2222-3333-444455556666".into() }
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
}
