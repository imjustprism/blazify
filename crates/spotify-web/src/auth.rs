//! The browser half of the PKCE login: the authorize link and the loopback
//! callback that receives the code.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use blazify_model::ClientId;
use sha2::{Digest, Sha256};
use url::Url;

use crate::WebError;

/// The loopback port the listener registers in their Spotify app.
pub(crate) const REDIRECT_PORT: u16 = 8898;
/// The redirect URI the listener registers in their Spotify app.
pub(crate) const REDIRECT_URI: &str = "http://127.0.0.1:8898/callback";
/// The path of the callback inside [`REDIRECT_URI`].
const CALLBACK_PATH: &str = "/callback";
/// Spotify's authorize page.
const AUTHORIZE_URL: &str = "https://accounts.spotify.com/authorize";
/// The scopes blazify asks for: read the liked songs, read and control the
/// player, read the playlists, and the three Spotify's in-app player needs.
pub(crate) const SCOPES: &str = "user-library-read user-read-playback-state \
                                user-modify-playback-state streaming user-read-email \
                                user-read-private \
                                playlist-read-private playlist-read-collaborative";
/// Random bytes behind the code verifier. 32 bytes encode to 43 characters,
/// the shortest verifier Spotify accepts.
const VERIFIER_LEN_BYTES: usize = 32;
/// Random bytes behind the `state` value.
const STATE_LEN_BYTES: usize = 16;
/// How long the callback waits for the browser.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
/// Pause between two looks at the callback socket.
const ACCEPT_POLL: Duration = Duration::from_millis(50);
/// How long one browser connection may take to send its request line.
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest request line read from the browser, in bytes.
const MAX_REQUEST_LINE_BYTES: u64 = 8 * 1024;
/// The page shown in the browser after a login that worked.
const DONE_PAGE: &str = "<!doctype html><title>Blazify</title><body style=\"font-family:sans-serif;background:#111;color:#eee\"><h2>Connected.</h2><p>You can close this tab and go back to Blazify.</p>";

/// The secrets of one login attempt.
pub struct Pkce {
    /// The verifier sent with the code exchange.
    pub(crate) verifier: String,
    /// The SHA-256 of the verifier, sent with the authorize link.
    challenge: String,
    /// The value Spotify must echo back, so a foreign callback is refused.
    state: String,
}

impl std::fmt::Debug for Pkce {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pkce(redacted)")
    }
}

/// The one-time code Spotify hands to the callback.
pub struct AuthCode(pub(crate) String);

impl std::fmt::Debug for AuthCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AuthCode(redacted)")
    }
}

/// Returns `len` random bytes as unpadded URL-safe base64.
fn random_token<const LEN: usize>() -> Result<String, WebError> {
    let mut bytes = [0_u8; LEN];
    getrandom::fill(&mut bytes).map_err(WebError::Random)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Pkce {
    /// Returns fresh secrets for one login attempt.
    ///
    /// # Errors
    ///
    /// Fails when the system random source fails.
    pub fn generate() -> Result<Self, WebError> {
        let verifier = random_token::<VERIFIER_LEN_BYTES>()?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Ok(Self {
            verifier,
            challenge,
            state: random_token::<STATE_LEN_BYTES>()?,
        })
    }
}

/// Returns the link the listener opens in their browser to log in.
pub fn authorize_url(client_id: &ClientId, pkce: &Pkce) -> String {
    let mut url = String::from(AUTHORIZE_URL);
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", client_id.as_str())
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", REDIRECT_URI)
        .append_pair("scope", SCOPES)
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", &pkce.challenge)
        .append_pair("state", &pkce.state)
        .finish();
    url.push('?');
    url.push_str(&query);
    url
}

/// Wraps a socket error with the callback port.
fn callback_error(source: std::io::Error) -> WebError {
    WebError::Callback {
        port: REDIRECT_PORT,
        source,
    }
}

/// Opens the loopback socket the browser is sent back to.
///
/// # Errors
///
/// Fails when the port is taken or the socket cannot be set up.
pub fn bind_callback_listener() -> Result<TcpListener, WebError> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, REDIRECT_PORT));
    let listener = TcpListener::bind(address).map_err(callback_error)?;
    listener.set_nonblocking(true).map_err(callback_error)?;
    Ok(listener)
}

/// What one browser request to the callback socket turned out to be.
enum Callback {
    /// The login worked and carries the code.
    Code(AuthCode),
    /// Spotify reported an error, such as `access_denied`.
    Refused(String),
    /// A request that is not the login callback, such as a favicon fetch.
    Unrelated,
}

/// Compares two texts without stopping at the first difference.
fn constant_time_eq(left: &str, right: &str) -> bool {
    left.len() == right.len()
        && left
            .bytes()
            .zip(right.bytes())
            .fold(0_u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// Reads the target of a `GET <target> HTTP/1.1` request line.
fn parse_callback(request_line: &str, expected_state: &str) -> Callback {
    let mut parts = request_line.split_ascii_whitespace();
    let (Some("GET"), Some(target)) = (parts.next(), parts.next()) else {
        return Callback::Unrelated;
    };
    let Ok(url) = Url::parse("http://127.0.0.1").and_then(|base| base.join(target)) else {
        return Callback::Unrelated;
    };
    if url.path() != CALLBACK_PATH {
        return Callback::Unrelated;
    }
    let (mut code, mut state, mut error) = (None, None, None);
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "code" => code = Some(value.into_owned()),
            "state" => state = Some(value.into_owned()),
            "error" => error = Some(value.into_owned()),
            _ => {}
        }
    }
    if !state.is_some_and(|state| constant_time_eq(&state, expected_state)) {
        return Callback::Unrelated;
    }
    match (code, error) {
        (Some(code), _) => Callback::Code(AuthCode(code)),
        (None, Some(error)) => Callback::Refused(error),
        (None, None) => Callback::Unrelated,
    }
}

/// Reads one browser request and answers it.
fn serve(stream: TcpStream, expected_state: &str) -> Result<Callback, std::io::Error> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(REQUEST_READ_TIMEOUT))?;
    let mut request_line = String::new();
    BufReader::new((&stream).take(MAX_REQUEST_LINE_BYTES)).read_line(&mut request_line)?;
    let callback = parse_callback(&request_line, expected_state);
    let (status, body) = match &callback {
        Callback::Code(_) => ("200 OK", DONE_PAGE),
        Callback::Refused(_) => ("200 OK", "Spotify refused the login. Go back to Blazify."),
        Callback::Unrelated => ("404 Not Found", ""),
    };
    let mut stream = stream;
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    Ok(callback)
}

/// Waits for the browser to come back with the code of this login attempt.
///
/// # Errors
///
/// Fails when nobody logs in within five minutes, when Spotify refuses the
/// login or when the socket fails.
pub fn wait_for_code(listener: &TcpListener, pkce: &Pkce) -> Result<AuthCode, WebError> {
    let deadline = Instant::now() + LOGIN_TIMEOUT;
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((stream, _)) => match serve(stream, &pkce.state) {
                Ok(Callback::Code(code)) => return Ok(code),
                Ok(Callback::Refused(error)) => return Err(WebError::LoginRefused(error)),
                Ok(Callback::Unrelated) | Err(_) => {}
            },
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL);
            }
            Err(error) => return Err(callback_error(error)),
        }
    }
    Err(WebError::LoginTimedOut {
        seconds: LOGIN_TIMEOUT.as_secs(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_is_the_sha256_of_the_verifier() {
        // The pair from RFC 7636 appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn generated_verifier_is_43_characters_and_states_differ() {
        let (first, second) = (Pkce::generate().unwrap(), Pkce::generate().unwrap());
        assert_eq!(first.verifier.len(), 43);
        assert_ne!(first.state, second.state);
        assert_ne!(first.verifier, second.verifier);
    }

    #[test]
    fn callback_with_the_right_state_gives_the_code() {
        let line = "GET /callback?code=abc123&state=good HTTP/1.1";
        assert!(
            matches!(parse_callback(line, "good"), Callback::Code(AuthCode(code)) if code == "abc123")
        );
    }

    #[test]
    fn callback_with_a_foreign_state_is_ignored() {
        let line = "GET /callback?code=abc123&state=evil HTTP/1.1";
        assert!(matches!(parse_callback(line, "good"), Callback::Unrelated));
    }

    #[test]
    fn callback_error_is_reported_and_other_paths_are_ignored() {
        let denied = "GET /callback?error=access_denied&state=good HTTP/1.1";
        assert!(
            matches!(parse_callback(denied, "good"), Callback::Refused(error) if error == "access_denied")
        );
        assert!(matches!(
            parse_callback("GET /favicon.ico HTTP/1.1", "good"),
            Callback::Unrelated
        ));
        assert!(matches!(parse_callback("", "good"), Callback::Unrelated));
    }

    #[test]
    fn authorize_url_carries_every_required_parameter() {
        let client_id = ClientId::parse("0123456789abcdef0123456789abcdef").unwrap();
        let pkce = Pkce {
            verifier: "v".into(),
            challenge: "chal".into(),
            state: "st".into(),
        };
        assert_eq!(
            authorize_url(&client_id, &pkce),
            "https://accounts.spotify.com/authorize?client_id=0123456789abcdef0123456789abcdef&response_type=code&redirect_uri=http%3A%2F%2F127.0.0.1%3A8898%2Fcallback&scope=user-library-read+user-read-playback-state+user-modify-playback-state+streaming+user-read-email+user-read-private+playlist-read-private+playlist-read-collaborative&code_challenge_method=S256&code_challenge=chal&state=st"
        );
    }
}
