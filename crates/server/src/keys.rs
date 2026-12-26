//! The public keys of Accounts, with which this server checks who signed a session.
use super::*;
use silicon_accounts_client::{Claims, Jwks, TokenError, VerifyOptions, verify_access_token};
use std::time::{Duration, Instant};

/// So long the stored keys are used without asking Accounts.
const KEEP: Duration = Duration::from_secs(5 * 60);
/// Tokens that name an unknown key make this server ask Accounts at most so often.
const AGAIN: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Keys {
    stored: Mutex<Option<(Instant, Arc<Jwks>)>>,
    /// When a token last named a key that is not stored.
    searched: Mutex<Option<Instant>>,
}

impl Keys {
    /// What a session token says, after its signature and all its dates were checked. Whether the
    /// person still has access, only Accounts knows.
    pub async fn claims(&self, accounts: &AccountsClient, token: &str) -> Result<Claims> {
        let stored = self.stored.lock().unwrap().clone();
        let (keys, new) = match stored {
            Some((when, keys)) if when.elapsed() < KEEP => (keys, false),
            _ => (self.load(accounts).await?, true),
        };
        let checked = match check(&keys, token) {
            // Accounts may have a new key. When it does not answer, the stored ones stay.
            Err(silicon_accounts_client::Error::Token(TokenError::UnknownKey { .. }))
                if !new && self.may_search() =>
            {
                let keys = self.load(accounts).await?;
                check(&keys, token)
            }
            checked => checked,
        };
        checked.map_err(|_| {
            Error::new(
                401,
                "invalid_token",
                "This interface management session is invalid or expired.",
            )
        })
    }
    async fn load(&self, accounts: &AccountsClient) -> Result<Arc<Jwks>> {
        // Nobody waits for another request here: when Accounts is slow, each fails on its own.
        let keys = Arc::new(accounts.jwks().await.map_err(sdk_error)?);
        *self.stored.lock().unwrap() = Some((Instant::now(), keys.clone()));
        Ok(keys)
    }
    fn may_search(&self) -> bool {
        let mut searched = self.searched.lock().unwrap();
        let may = searched.is_none_or(|when| when.elapsed() >= AGAIN);
        if may {
            *searched = Some(Instant::now());
        }
        may
    }
    /// As if so much time had passed.
    #[cfg(test)]
    pub fn age(&self, by: Duration) {
        if let Some((when, _)) = &mut *self.stored.lock().unwrap() {
            *when -= by;
        }
        if let Some(when) = &mut *self.searched.lock().unwrap() {
            *when -= by;
        }
    }
}

fn check(keys: &Jwks, token: &str) -> silicon_accounts_client::Result<Claims> {
    let mut options = VerifyOptions::for_app("silicon-interfaces");
    options.audiences.push("developer".into());
    verify_access_token(keys, token, &options)
}
