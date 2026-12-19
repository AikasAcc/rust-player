use super::{Result, Service, agent, error};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{
    io::{Read, Write},
    net::TcpListener,
    time::{Duration, Instant},
};
use url::Url;

pub(super) const REDIRECT: &str = "http://127.0.0.1:48973/";
pub(super) struct Login {
    listener: TcpListener,
    service: Service,
    client: String,
    secret: String,
    verifier: String,
    state: String,
}
pub(super) fn desktop_client(bytes: &[u8]) -> Result<(String, String)> {
    let bad = "Choose a Google Desktop OAuth client JSON file.";
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| bad)?;
    let installed = &value["installed"];
    let field = |key: &str| {
        installed[key]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control))
            .ok_or_else(|| bad.to_owned())
    };
    let id = field("client_id")?;
    if !id.ends_with(".apps.googleusercontent.com") {
        return Err(bad.to_owned());
    }
    Ok((id.into(), field("client_secret")?.into()))
}
#[test]
fn desktop_client_accepts_only_installed_apps() {
    let sample=br#"{"installed":{"client_id":"test.apps.googleusercontent.com","client_secret":"demo","auth_uri":"https://untrusted.invalid"}}"#;
    assert_eq!(desktop_client(sample).unwrap().1, "demo");
    assert!(desktop_client(br#"{"web":{"client_secret":"demo"}}"#).is_err());
    assert!(
        desktop_client(br#"{"installed":{"client_id":"test.apps.googleusercontent.com"}}"#)
            .is_err()
    );
}
fn nonce() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}
fn callback(target: &str, state: &str) -> Option<Result<String>> {
    if !target.starts_with("/?") {
        return None;
    }
    let mut code = None;
    let mut valid = false;
    for (k, v) in url::form_urlencoded::parse(&target.as_bytes()[2..]) {
        match k.as_ref() {
            "state" => valid = v == state,
            "code" => code = Some(v.into_owned()),
            _ => {}
        }
    }
    valid.then(|| {
        code.filter(|s| !s.is_empty())
            .ok_or_else(|| "Sign-in cancelled.".into())
    })
}
impl Login {
    pub(super) fn begin(
        service: Service,
        client: String,
        secret: String,
    ) -> Result<(Self, String)> {
        let listener = TcpListener::bind("127.0.0.1:48973")
            .map_err(|_| "Local sign-in port 48973 is busy.")?;
        listener
            .set_nonblocking(true)
            .map_err(|_| "Cannot start sign-in.")?;
        let verifier = nonce();
        let state = nonce();
        let (endpoint, scope) = match service {
            Service::Spotify => (
                "https://accounts.spotify.com/authorize",
                "playlist-read-private playlist-read-collaborative playlist-modify-private playlist-modify-public user-library-read user-library-modify",
            ),
            Service::SoundCloud => ("https://secure.soundcloud.com/authorize", ""),
            Service::YouTube => (
                "https://accounts.google.com/o/oauth2/v2/auth",
                "https://www.googleapis.com/auth/youtube.force-ssl",
            ),
        };
        let mut url = Url::parse(endpoint).unwrap();
        let challenge = URL_SAFE_NO_PAD.encode(crate::digest::sha256(verifier.as_bytes())?);
        url.query_pairs_mut().extend_pairs([
            ("client_id", client.as_str()),
            ("response_type", "code"),
            ("redirect_uri", REDIRECT),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]);
        if !scope.is_empty() {
            url.query_pairs_mut().append_pair("scope", scope);
        }
        Ok((
            Self {
                listener,
                service,
                client,
                secret,
                verifier,
                state,
            },
            url.into(),
        ))
    }
    pub(super) fn finish(self, cancel: &std::sync::atomic::AtomicBool) -> Result<Token> {
        let started = Instant::now();
        let code = loop {
            if cancel.load(std::sync::atomic::Ordering::Relaxed)
                || started.elapsed() > Duration::from_secs(180)
            {
                return Err("Sign-in timed out.".into());
            }
            let Ok((mut socket, _)) = self.listener.accept() else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            if socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .is_err()
            {
                continue;
            }
            let mut request = [0; 8192];
            let mut len = 0;
            while len < request.len() && !request[..len].contains(&b'\n') {
                match socket.read(&mut request[len..]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => len += n,
                }
            }
            let line = String::from_utf8_lossy(&request[..len]);
            let Some(result) = line
                .strip_prefix("GET ")
                .and_then(|l| l.split_whitespace().next())
                .and_then(|t| callback(t, &self.state))
            else {
                continue;
            };
            // Strip the one-time authorization code from the browser address bar.
            let _ = socket.write_all(concat!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n",
                "Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n",
                "Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; frame-ancestors 'none'\r\n",
                "Connection: close\r\n\r\n",
                "<!doctype html><title>Rust Player</title>",
                "<script>history.replaceState(null,'','/')</script>",
                "<p>Return to Rust Player to check sign-in. You can close this tab.</p>"
            ).as_bytes());
            break result?;
        };
        let endpoint = match self.service {
            Service::Spotify => "https://accounts.spotify.com/api/token",
            Service::SoundCloud => "https://secure.soundcloud.com/oauth/token",
            Service::YouTube => "https://oauth2.googleapis.com/token",
        };
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", REDIRECT),
            ("client_id", &self.client),
            ("code_verifier", &self.verifier),
        ];
        if self.service != Service::Spotify {
            form.push(("client_secret", &self.secret));
        }
        let mut response = agent()
            .post(endpoint)
            .header("Accept", "application/json")
            .send_form(form)
            .map_err(error)?;
        super::check_response(self.service, "sign-in", &mut response)?;
        let token = read_token(response)?;
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("Sign-in cancelled.".into());
        }
        Ok(token)
    }
}

#[derive(serde::Deserialize)]
pub(super) struct Token {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_in: Option<u64>,
}
fn read_token(mut response: ureq::http::Response<ureq::Body>) -> Result<Token> {
    response
        .body_mut()
        .with_config()
        .limit(65536)
        .read_json::<Token>()
        .ok()
        .filter(|t| !t.access_token.is_empty())
        .ok_or_else(|| "Invalid token response. Please sign in again.".into())
}
pub(super) fn refresh(client: &str, refresh: &str) -> Result<Option<Token>> {
    let mut response = agent()
        .post("https://accounts.spotify.com/api/token")
        .send_form([
            ("grant_type", "refresh_token"),
            ("client_id", client),
            ("refresh_token", refresh),
        ])
        .map_err(error)?;
    if response.status().as_u16() == 400 {
        let body = response
            .body_mut()
            .with_config()
            .limit(8192)
            .read_json::<serde_json::Value>()
            .unwrap_or_default();
        if body["error"] == "invalid_grant" {
            return Ok(None);
        }
        return Err("Spotify declined the session refresh. Sign in again.".into());
    }
    super::check_response(Service::Spotify, "refresh", &mut response)?;
    read_token(response).map(Some)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_callback_state() {
        assert!(callback("/?state=wrong&code=x", "ok").is_none());
        assert_eq!(
            callback("/?code=a%2Bb&state=ok", "ok").unwrap().unwrap(),
            "a+b"
        );
        assert!(callback("/?error=denied&state=ok", "ok").unwrap().is_err());
    }
    #[test]
    fn rfc7636_challenge() {
        assert_eq!(
            URL_SAFE_NO_PAD.encode(
                crate::digest::sha256(b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk").unwrap()
            ),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }
}
