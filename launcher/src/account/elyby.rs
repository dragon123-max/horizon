//! Ely.by OAuth 2.0 authorization with PKCE.

use super::{Account, Accounts};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const ELYBY_CLIENT_ID_NOT_CONFIGURED: &str =
    "This build has no Ely.by sign-in (ELYBY_CLIENT_ID), so Ely.by sign-in cannot start.";
pub const ELYBY_CLIENT_ID_PLACEHOLDER: &str = "YOUR_ELYBY_CLIENT_ID";

pub fn client_id() -> Option<String> {
    Some(
        std::env::var("ELYBY_CLIENT_ID")
        .ok()
        .or_else(|| option_env!("ELYBY_CLIENT_ID").map(str::to_owned))
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty() && id != ELYBY_CLIENT_ID_PLACEHOLDER)
        .unwrap_or_else(|| "horizon-launcher6".into()),
    )
}

fn authorize_url() -> String {
    std::env::var("ELYBY_AUTHORIZE_URL")
        .unwrap_or_else(|_| "https://account.ely.by/oauth2/v1".into())
}

fn token_url() -> String {
    std::env::var("ELYBY_TOKEN_URL")
        .unwrap_or_else(|_| "https://account.ely.by/api/oauth2/v1/token".into())
}

fn profile_url() -> String {
    std::env::var("ELYBY_PROFILE_URL")
        .unwrap_or_else(|_| "https://account.ely.by/api/account/v1/info".into())
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ElyByAccount {
    pub uuid: String,
    pub username: String,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct ElyBySecrets {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: u64,
}

impl std::fmt::Debug for ElyBySecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ElyBySecrets(<hidden>)")
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn expires_soon() -> u64 {
    now() + 300
}

fn random_verifier() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("getrandom");
    base64_url(&bytes)
}

fn base64_url(bytes: &[u8]) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    URL_SAFE_NO_PAD.encode(bytes)
}

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn callback(listener: &TcpListener) -> Result<String, String> {
    listener
        .set_nonblocking(true)
        .map_err(|_| "Could not configure the Ely.by sign-in callback.")?;
    let deadline = std::time::Instant::now() + Duration::from_secs(300);
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                if let Ok(code) = read_callback_code(&mut stream) {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<html><body><h2>Ely.by sign-in complete</h2><p>You can close this window.</p></body></html>",
                    );
                    return Ok(code);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if std::time::Instant::now() >= deadline {
                    return Err("Ely.by sign-in timed out.".into());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return Err("Could not receive the Ely.by sign-in callback.".into()),
        }
    }
}

fn read_callback_code(stream: &mut TcpStream) -> Result<String, String> {
    let mut request = [0u8; 4096];
    let n = stream.read(&mut request).map_err(|_| "No Ely.by callback")?;
    let request = String::from_utf8_lossy(&request[..n]);
    let path = request
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .ok_or("Invalid Ely.by callback")?;
    let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
    for part in query.split('&') {
        if let Some(code) = part.strip_prefix("code=") {
            return Ok(code.to_string());
        }
        if let Some(error) = part.strip_prefix("error=") {
            return Err(format!("Ely.by sign-in failed: {error}"));
        }
    }
    Err("Ely.by callback has no authorization code".into())
}

fn token_request(form: &[(&str, &str)]) -> Result<serde_json::Value, String> {
    crate::backend::agent("https://account.ely.by")
        .post(&token_url())
        .send_form(form)
        .map_err(|e| format!("Ely.by token request failed: {e}"))?
        .into_json()
        .map_err(|e| format!("Ely.by returned an invalid token response: {e}"))
}

fn profile(access_token: &str) -> Result<ElyByAccount, String> {
    let response = crate::backend::agent("https://account.ely.by")
        .get(&profile_url())
        .set("Authorization", &format!("Bearer {access_token}"))
        .call()
        .map_err(|e| format!("Could not read Ely.by profile: {e}"))?;
    let json: serde_json::Value = response
        .into_json()
        .map_err(|_| "Ely.by returned an invalid profile".to_string())?;
    let uuid = json
        .get("uuid")
        .or_else(|| json.get("id"))
        .and_then(|v| v.as_str())
        .or_else(|| json.pointer("/data/uuid").and_then(|v| v.as_str()))
        .ok_or("Ely.by profile has no UUID")?;
    let username = json
        .get("username")
        .or_else(|| json.get("name"))
        .or_else(|| json.get("preferred_username"))
        .and_then(|v| v.as_str())
        .or_else(|| json.pointer("/data/username").and_then(|v| v.as_str()))
        .ok_or("Ely.by profile has no username")?;
    Ok(ElyByAccount {
        uuid: uuid.replace('-', "").to_lowercase(),
        username: username.to_string(),
    })
}

pub fn sign_in() -> Result<(ElyByAccount, ElyBySecrets), String> {
    let client_id = client_id().ok_or(ELYBY_CLIENT_ID_NOT_CONFIGURED)?;
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|_| "Could not start the Ely.by sign-in callback.")?;
    let port = listener.local_addr().map_err(|_| "No Ely.by callback port")?.port();
    // Desktop loopback redirect: Ely.by registers the 127.0.0.1 loopback application,
    // while the ephemeral port is selected locally for PKCE callback traffic.
    let redirect_uri = format!("http://127.0.0.1:{port}");
    let verifier = random_verifier();
    let challenge = base64_url(&Sha256::digest(verifier.as_bytes()));
    let authorization = format!(
        "{}?client_id={}&redirect_uri={}&response_type=code&code_challenge={}&code_challenge_method=S256&scope={}",
        authorize_url(),
        percent_encode(&client_id),
        percent_encode(&redirect_uri),
        percent_encode(&challenge),
        percent_encode("account_info offline_access minecraft_server_session")
    );
    crate::private_window::open(&authorization)
        .map_err(|e| format!("Could not open Ely.by sign-in: {e}"))?;
    let code = callback(&listener)?;
    let token = token_request(&[
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", &redirect_uri),
        ("client_id", &client_id),
        ("code_verifier", &verifier),
    ])?;
    let access_token = token
        .get("access_token")
        .and_then(|v| v.as_str())
        .ok_or("Ely.by did not return an access token")?;
    let refresh_token = token
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let expires_in = token
        .get("expires_in")
        .and_then(|v| v.as_u64())
        .unwrap_or(3600);
    let account = profile(access_token)?;
    Ok((
        account,
        ElyBySecrets {
            access_token: access_token.to_string(),
            refresh_token: refresh_token.to_string(),
            expires_at: now() + expires_in,
        },
    ))
}

pub fn refresh(secrets: &ElyBySecrets, client_id: &str) -> Result<ElyBySecrets, String> {
    if secrets.refresh_token.is_empty() {
        return Err("Ely.by did not return a refresh token.".into());
    }
    let token = token_request(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", &secrets.refresh_token),
        ("client_id", client_id),
    ])?;
    let access_token = token
        .get("access_token")
        .and_then(|v| v.as_str())
        .ok_or("Ely.by did not return a refreshed access token")?;
    let refresh_token = token
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .unwrap_or(&secrets.refresh_token);
    let expires_in = token
        .get("expires_in")
        .and_then(|v| v.as_u64())
        .unwrap_or(3600);
    Ok(ElyBySecrets {
        access_token: access_token.to_string(),
        refresh_token: refresh_token.to_string(),
        expires_at: now() + expires_in,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum ElyBySignInState {
    Starting,
    Done(Result<Account, String>),
}

pub struct ElyBySignIn {
    state: Arc<Mutex<ElyBySignInState>>,
}

impl ElyBySignIn {
    pub fn start() -> Self {
        let state = Arc::new(Mutex::new(ElyBySignInState::Starting));
        let thread_state = state.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let (ely, secrets) = sign_in()?;
                let account = Account {
                    uuid: format!("elyby:{}", ely.uuid),
                    name: ely.username,
                    skin: None,
                    cape: None,
                };
                let store = super::store();
                let _operation = super::session::lock(store)
                    .map_err(|e| e.to_string())?;
                store
                    .set(&account.uuid, &serde_json::to_string(&secrets).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
                let mut accounts = Accounts::load();
                if let Some(existing) = accounts.accounts.iter_mut().find(|a| a.uuid == account.uuid) {
                    *existing = account.clone();
                } else {
                    accounts.accounts.push(account.clone());
                }
                accounts.selected = Some(account.uuid.clone());
                accounts.save().map_err(|e| e.to_string())?;
                Ok(account)
            })();
            *thread_state.lock().unwrap() = ElyBySignInState::Done(result);
        });
        Self { state }
    }

    pub fn state(&self) -> ElyBySignInState {
        self.state.lock().unwrap().clone()
    }
}
