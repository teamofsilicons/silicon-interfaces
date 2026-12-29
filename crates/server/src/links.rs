//! Saved rows keep the links they were saved with, and are never rewritten. Links to uploaded files
//! and to profile photos from before December 2026 name the old addresses of Interfaces and
//! Accounts. This gives them today's address when a row is read.
use super::*;

const OLD_FILES: &str = "https://api.interfaces.teamofsilicons.com/v1/";
const OLD_PHOTOS: &str = "https://accounts.teamofsilicons.com/v1/photos/";

impl Config {
    fn current_link(&self, link: &str) -> Option<String> {
        let (backend, path, rest) = if let Some(rest) = link.strip_prefix(OLD_FILES) {
            (&self.public_url, "/v1/", rest)
        } else {
            (
                &self.accounts_url,
                "/v1/photos/",
                link.strip_prefix(OLD_PHOTOS)?,
            )
        };
        // A text that begins with a link is a text, not a link.
        (!rest.contains(char::is_whitespace))
            .then(|| format!("{}{path}{rest}", backend.trim_end_matches('/')))
    }

    /// A saved value with its old links at today's addresses. Use it for everything that is read
    /// from a saved row to be shown, checked or changed. The one exception is a save that still
    /// waits for Accounts: Accounts compares it with the first try, so it is sent as it was saved.
    pub fn current_links(&self, mut saved: Value) -> Value {
        fn walk(config: &Config, value: &mut Value) {
            match value {
                Value::String(link) => {
                    if let Some(current) = config.current_link(link) {
                        *link = current;
                    }
                }
                Value::Array(items) => items.iter_mut().for_each(|v| walk(config, v)),
                Value::Object(fields) => fields.values_mut().for_each(|v| walk(config, v)),
                _ => {}
            }
        }
        walk(self, &mut saved);
        saved
    }

    /// The interface in a saved `state`.
    pub fn interface(&self, state: Value) -> Result<Interface> {
        Ok(serde_json::from_value(self.current_links(state))?)
    }
}
