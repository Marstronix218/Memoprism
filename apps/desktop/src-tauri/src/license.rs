//! Invite-only beta. Only explicit sign-in commands use the network.
//! The running app reads immutable, verified claims loaded at startup.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};
use uuid::Uuid;

const ENDPOINT: &str = "https://memoprism.com/api/license";
const PUBLIC_KEY: &str = "eAHdOGmt0ShEcfEbrUIgZI2N8Ne9tV7H31aTcwFz58o";
const STORAGE_ERROR: &str =
    "Couldn’t save activation. Check your Mac’s free space and permissions.";
const NETWORK_ERROR: &str = "Couldn’t reach Memoprism. Check your connection and try again.";
const INVALID: &str = "Couldn’t verify activation. Check your Mac’s date and time and try again.";

static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
static CLAIMS: OnceLock<Claims> = OnceLock::new();

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Claims {
    product: String,
    device: Uuid,
    email: String,
    issued_at: i64,
    expires_at: i64,
}

impl Claims {
    fn valid_at(&self, now: i64) -> bool {
        now >= self.issued_at.saturating_sub(300) && now < self.expires_at
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn load(directory: &Path) -> Option<Claims> {
    let id = fs::read_to_string(directory.join("installation-id"))
        .ok()?
        .parse()
        .ok()?;
    let token = fs::read_to_string(directory.join("beta.license")).ok()?;
    verify(&token, id, PUBLIC_KEY)
}

pub(crate) fn init(directory: &Path) {
    let _ = DIRECTORY.set(directory.to_owned());
    if let Some(claims) = load(directory) {
        let _ = CLAIMS.set(claims);
    }
}

pub(crate) fn active() -> bool {
    cfg!(debug_assertions) || CLAIMS.get().is_some_and(|claims| claims.valid_at(now()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    active: bool,
    expires_at: Option<i64>,
    email: Option<String>,
}

#[tauri::command]
pub(crate) fn license_status() -> Status {
    Status {
        active: active(),
        expires_at: CLAIMS.get().map(|c| c.expires_at),
        email: CLAIMS.get().map(|c| c.email.clone()),
    }
}

fn save(path: &Path, value: &str) -> Result<(), String> {
    let temp = path.with_extension(Uuid::new_v4().to_string());
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(value.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, path)
    })();
    result.map_err(|_| {
        let _ = fs::remove_file(temp);
        STORAGE_ERROR.to_string()
    })
}

fn installation(directory: &Path) -> Result<Uuid, String> {
    let path = directory.join("installation-id");
    if let Ok(id) = fs::read_to_string(&path) {
        if let Ok(parsed) = id.parse() {
            return Ok(parsed);
        }
    }
    let id = Uuid::new_v4();
    save(&path, &id.to_string())?;
    Ok(id)
}

#[derive(Deserialize)]
struct Reply {
    ok: Option<bool>,
    error: Option<String>,
    license: Option<String>,
}

async fn post(body: serde_json::Value) -> Result<Reply, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let client: ureq::Agent = ureq::Agent::config_builder()
            .https_only(true)
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(25)))
            .build()
            .into();
        let mut response = client
            .post(ENDPOINT)
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .map_err(|_| NETWORK_ERROR)?;
        let text = response
            .body_mut()
            .with_config()
            .limit(8192)
            .read_to_string()
            .map_err(|_| NETWORK_ERROR)?;
        let reply: Reply = serde_json::from_str(&text).map_err(|_| NETWORK_ERROR)?;
        if !response.status().is_success() || reply.ok != Some(true) {
            return Err(reply.error.unwrap_or_else(|| NETWORK_ERROR.to_string()));
        }
        Ok(reply)
    })
    .await
    .map_err(|_| NETWORK_ERROR)?
}

#[tauri::command]
pub(crate) async fn license_request(email: String) -> Result<(), String> {
    post(serde_json::json!({"action":"request","email":email})).await?;
    Ok(())
}

#[tauri::command]
pub(crate) async fn license_activate(email: String, code: String) -> Result<(), String> {
    let directory = DIRECTORY.get().ok_or(STORAGE_ERROR)?;
    let device = installation(directory)?;
    let email = email.trim().to_ascii_lowercase();
    let reply =
        post(serde_json::json!({"action":"activate","email":email,"code":code,"device":device}))
            .await?;
    save_activation(directory, device, reply, Some(&email))
}

fn valid_ticket(ticket: &str) -> bool {
    ticket.len() == 32
        && ticket
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

#[tauri::command]
pub(crate) async fn license_redeem(ticket: String) -> Result<(), String> {
    let ticket = ticket.trim();
    if !valid_ticket(ticket) {
        return Err("Paste the complete Mac activation code from the Memoprism website.".into());
    }
    let directory = DIRECTORY.get().ok_or(STORAGE_ERROR)?;
    let device = installation(directory)?;
    let reply =
        post(serde_json::json!({"action":"redeem","ticket":ticket,"device":device})).await?;
    save_activation(directory, device, reply, None)
}

fn save_activation(
    directory: &Path,
    device: Uuid,
    reply: Reply,
    email: Option<&str>,
) -> Result<(), String> {
    let token = reply.license.ok_or(INVALID)?;
    let claims = verify(&token, device, PUBLIC_KEY).ok_or(INVALID)?;
    if email.is_some_and(|email| claims.email != email) || !claims.valid_at(now()) {
        return Err(INVALID.into());
    }
    save(&directory.join("beta.license"), &token)
}

#[tauri::command]
pub(crate) fn license_restart(app: tauri::AppHandle) -> Result<(), String> {
    if !DIRECTORY
        .get()
        .and_then(|path| load(path))
        .is_some_and(|claims| claims.valid_at(now()))
    {
        return Err(INVALID.into());
    }
    app.request_restart();
    Ok(())
}

fn verify(token: &str, device: Uuid, public_key: &str) -> Option<Claims> {
    let (payload, signature) = token.split_once('.')?;
    let payload = B64.decode(payload).ok()?;
    let signature = B64.decode(signature).ok()?;
    let key = B64.decode(public_key).ok()?;
    if !signature_valid(&key, &payload, &signature) {
        return None;
    }
    let claims: Claims = serde_json::from_slice(&payload).ok()?;
    (claims.product == "memoprism-beta-v1"
        && claims.device == device
        && claims.issued_at > 0
        && claims.expires_at > claims.issued_at
        && claims.expires_at - claims.issued_at <= 14 * 86400)
        .then_some(claims)
}

fn signature_valid(key: &[u8], message: &[u8], signature: &[u8]) -> bool {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(message, signature)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    // Produced by the website's activate() with an ephemeral test key.
    const FIXTURE:&str = "eyJwcm9kdWN0IjoibWVtb3ByaXNtLWJldGEtdjEiLCJlbWFpbCI6ImZpeHR1cmVAZXhhbXBsZS5pbnZhbGlkIiwiZGV2aWNlIjoiMmNkY2YxOGItZTI0OC00N2Y2LWFmZTQtZmUwMDQ2NTljZDNkIiwiaXNzdWVkQXQiOjE4MDAwMDAwMDAsImV4cGlyZXNBdCI6MTgwMTIwOTYwMH0.bPBacEzDyG61ccAEZ2TbxAKSPav9oy9jxKrBfSl1j4CAmK268ot_BBjh5Q3f5pgh05e7Hkn75YaJnPSoT6KeAg";
    const KEY: &str = "6_Vro0UmbD_jKJrMBAKRR0co1V9ckVTrg9c3-upyi-8";
    #[test]
    fn website_license_is_bound_to_device_key_and_time() {
        let device = "2cdcf18b-e248-47f6-afe4-fe004659cd3d".parse().unwrap();
        let claims = verify(FIXTURE, device, KEY).unwrap();
        assert!(claims.valid_at(1800000000));
        assert!(!claims.valid_at(1700000000));
        assert!(claims.valid_at(1801209599));
        assert!(!claims.valid_at(1801209600));
        assert!(verify(FIXTURE, Uuid::new_v4(), KEY).is_none());
        assert!(verify(FIXTURE, device, PUBLIC_KEY).is_none());
        assert!(verify(&format!("a{}", &FIXTURE[1..]), device, KEY).is_none());
        assert!(verify("bad.token", device, KEY).is_none());
    }

    #[test]
    fn browser_activation_codes_are_complete_and_url_safe() {
        assert!(valid_ticket("abcdefghijklmnopqrstuvwxyz0123_-"));
        for invalid in [
            "",
            "abcdefghijklmnopqrstuvwxyz0123_",
            "abcdefghijklmnopqrstuvwxyz0123_-a",
            "abcdefghijklmnopqrstuvwxyz0123 +",
            "abcdefghijklmnopqrstuvwxyz0123é",
        ] {
            assert!(!valid_ticket(invalid));
        }
    }

    #[test]
    fn installation_survives_restart_and_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let id = installation(dir.path()).unwrap();
        assert_eq!(installation(dir.path()).unwrap(), id);
        let file = dir.path().join("beta.license");
        save(&file, "old").unwrap();
        save(&file, FIXTURE).unwrap();
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read_to_string(file).unwrap(), FIXTURE);
        assert!(load(dir.path()).is_none());
    }
}
