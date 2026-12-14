//! The keychain entries that hold the listener's client id and refresh token.

use blazify_model::ClientId;

use crate::{RefreshToken, WebError};

/// The keychain service name of every blazify entry.
const SERVICE: &str = "blazify";
/// The entry that holds the client id.
const CLIENT_ID_ENTRY: &str = "spotify-client-id";
/// The entry that holds the refresh token.
const REFRESH_TOKEN_ENTRY: &str = "spotify-refresh-token";

/// The entry that holds the Soloist API key.
const SOLOIST_API_KEY_ENTRY: &str = "soloist-api-key";

/// The stored login of one listener.
#[derive(Debug, Clone)]
pub struct Credentials {
    /// The listener's own client id.
    pub client_id: ClientId,
    /// The token that buys access tokens.
    pub refresh_token: RefreshToken,
}

/// Reads one keychain entry, `None` when it does not exist.
fn read(entry: &'static str) -> Result<Option<String>, WebError> {
    let keychain_entry = keyring::Entry::new(SERVICE, entry)
        .map_err(|source| WebError::Keychain { entry, source })?;
    match keychain_entry.get_password() {
        Ok(text) => Ok(Some(text)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(source) => Err(WebError::Keychain { entry, source }),
    }
}

/// Writes one keychain entry.
fn write(entry: &'static str, text: &str) -> Result<(), WebError> {
    keyring::Entry::new(SERVICE, entry)
        .and_then(|keychain_entry| keychain_entry.set_password(text))
        .map_err(|source| WebError::Keychain { entry, source })
}

/// Returns the stored login, `None` when the listener never connected or the
/// stored client id is no longer a valid id.
///
/// # Errors
///
/// Fails when the keychain cannot be read.
pub fn load() -> Result<Option<Credentials>, WebError> {
    let (Some(client_id), Some(refresh_token)) =
        (read(CLIENT_ID_ENTRY)?, read(REFRESH_TOKEN_ENTRY)?)
    else {
        return Ok(None);
    };
    Ok(ClientId::parse(&client_id)
        .ok()
        .map(|client_id| Credentials {
            client_id,
            refresh_token: RefreshToken::new(refresh_token),
        }))
}

/// Stores the login in the keychain.
///
/// # Errors
///
/// Fails when the keychain refuses the write.
pub fn save(credentials: &Credentials) -> Result<(), WebError> {
    write(CLIENT_ID_ENTRY, credentials.client_id.as_str())?;
    write(REFRESH_TOKEN_ENTRY, credentials.refresh_token.expose())
}

/// Returns the stored Soloist API key text, `None` when none was stored.
///
/// # Errors
///
/// Fails when the keychain cannot be read.
pub fn load_soloist_api_key() -> Result<Option<String>, WebError> {
    read(SOLOIST_API_KEY_ENTRY)
}

/// Stores the Soloist API key text in the keychain.
///
/// # Errors
///
/// Fails when the keychain refuses the write.
pub fn save_soloist_api_key(api_key: &str) -> Result<(), WebError> {
    write(SOLOIST_API_KEY_ENTRY, api_key)
}
