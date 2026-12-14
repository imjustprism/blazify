//! The login shared by every engine thread: one refresh token, one access
//! token, refreshed by whichever thread finds it stale.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use blazify_spotify_web::credentials::{self, Credentials};
use blazify_spotify_web::{AccessToken, Client, WebError};

use crate::WorkError;

/// How long an access token is used before a new one is bought. Spotify's
/// tokens last an hour.
const ACCESS_TOKEN_LIFETIME: Duration = Duration::from_mins(50);

/// An access token and when it was bought.
struct Fresh {
    /// The token.
    token: AccessToken,
    /// When Spotify handed it out.
    obtained_at: Instant,
}

/// What the lock guards.
#[derive(Default)]
struct State {
    /// The stored login, `None` until the listener connects.
    credentials: Option<Credentials>,
    /// The newest access token.
    access: Option<Fresh>,
}

/// The login shared by the engine threads.
#[derive(Default)]
pub(crate) struct Auth {
    /// The login state. Held across a token refresh on purpose: Spotify may
    /// rotate the refresh token, so two refreshes must never run at once.
    state: Mutex<State>,
}

impl Auth {
    /// Locks the state. A thread that panicked while holding the lock left
    /// plain data behind, so the data is still used.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads the stored login from the keychain. Returns whether there is one.
    pub(crate) fn load(&self) -> Result<bool, WebError> {
        let loaded = credentials::load()?;
        let mut state = self.lock();
        state.credentials = loaded;
        Ok(state.credentials.is_some())
    }

    /// Stores a login that just succeeded, with its first access token.
    pub(crate) fn connect(
        &self,
        credentials: Credentials,
        access: AccessToken,
    ) -> Result<(), WebError> {
        credentials::save(&credentials)?;
        let mut state = self.lock();
        state.credentials = Some(credentials);
        state.access = Some(Fresh {
            token: access,
            obtained_at: Instant::now(),
        });
        Ok(())
    }

    /// Returns an access token, buying a new one when the held one is stale.
    pub(crate) fn access(&self, client: &Client) -> Result<AccessToken, WorkError> {
        let mut state = self.lock();
        if let Some(fresh) = &state.access
            && fresh.obtained_at.elapsed() < ACCESS_TOKEN_LIFETIME
        {
            return Ok(fresh.token.clone());
        }
        let Some(credentials) = state.credentials.as_mut() else {
            return Err(WorkError::NotConnected);
        };
        match client.refresh(&credentials.client_id, &credentials.refresh_token) {
            Ok(tokens) => {
                if let Some(rotated) = tokens.refresh {
                    credentials.refresh_token = rotated;
                    credentials::save(credentials)?;
                }
                state.access = Some(Fresh {
                    token: tokens.access.clone(),
                    obtained_at: Instant::now(),
                });
                Ok(tokens.access)
            }
            Err(WebError::LoginExpired) => {
                state.credentials = None;
                state.access = None;
                Err(WorkError::NotConnected)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Drops the held access token, so the next call buys a new one.
    pub(crate) fn expire_access(&self) {
        self.lock().access = None;
    }
}
