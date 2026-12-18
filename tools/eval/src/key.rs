//! The evaluation's API key: read from one environment variable, kept in memory, handed to
//! PageLamp through a `SecretBackend` of its own.
//!
//! It is never taken as an argument, stored, printed or written: `EvalKey` has no `Debug`,
//! `Display` or `Serialize`, `EvalSecrets` drops what PageLamp asks it to store, and every line
//! and file of the harness goes through `redact` (a provider's error message could repeat the
//! key it was sent).

use std::sync::Arc;

use pagelamp_core::secrets::SecretBackend;

/// The only place the key is read from.
pub const KEY_VARIABLE: &str = "PAGELAMP_EVAL_KEY";

/// What a redacted key looks like.
const REDACTED: &str = "[key]";

/// The key, if the environment had one.
#[derive(Default)]
pub struct EvalKey(Option<String>);

impl EvalKey {
    /// A key that isn't the environment's (the mock server's, and tests).
    pub fn new(key: &str) -> EvalKey {
        let key = key.trim();
        EvalKey((!key.is_empty()).then(|| key.to_string()))
    }

    /// Take the key out of the environment, so no child process inherits it.
    ///
    /// # Safety
    ///
    /// Nothing else may read or write the environment meanwhile: call it first in `main`, before
    /// any thread starts.
    pub unsafe fn take_from_environment() -> EvalKey {
        let key = std::env::var(KEY_VARIABLE).unwrap_or_default();
        // SAFETY: the caller promises that no other thread touches the environment.
        unsafe { std::env::remove_var(KEY_VARIABLE) };
        EvalKey::new(&key)
    }

    pub fn is_present(&self) -> bool {
        self.0.is_some()
    }

    /// For the facade call that adds a provider; never for output.
    pub(crate) fn expose(&self) -> Option<&str> {
        self.0.as_deref()
    }

    /// `text` without the key.
    pub fn redact(&self, text: &str) -> String {
        match &self.0 {
            Some(key) => text.replace(key.as_str(), REDACTED),
            None => text.to_string(),
        }
    }
}

/// Secrets for the evaluation's throwaway data folders: the key for the provider under test and
/// nothing else. The OS keychain is never touched.
pub struct EvalSecrets(pub Arc<EvalKey>);

impl SecretBackend for EvalSecrets {
    fn get(&self, account: &str) -> pagelamp_core::Result<Option<String>> {
        Ok(account
            .starts_with("llm:")
            .then(|| self.0.0.clone())
            .flatten())
    }

    /// PageLamp stores a provider's key when it is added: it is in memory already.
    fn set(&self, _: &str, _: &str) -> pagelamp_core::Result<()> {
        Ok(())
    }

    fn delete(&self, _: &str) -> pagelamp_core::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-demo-not-a-real-key";

    #[test]
    fn the_key_is_cut_out_of_any_text() {
        let key = EvalKey::new(&format!(" {KEY}\n"));
        assert_eq!(
            key.redact(&format!("invalid x-api-key: {KEY} ({KEY})")),
            "invalid x-api-key: [key] ([key])"
        );
        assert_eq!(EvalKey::new("  ").redact("as it was"), "as it was");
        assert!(!EvalKey::new("").is_present());
    }

    #[test]
    fn only_a_provider_s_account_gets_the_key_and_nothing_is_stored() {
        let secrets = EvalSecrets(Arc::new(EvalKey::new(KEY)));
        assert_eq!(secrets.get("llm:anthropic").unwrap().as_deref(), Some(KEY));
        assert_eq!(secrets.get("canvas:lms.example.edu").unwrap(), None);
        secrets.set("llm:anthropic", "another").unwrap();
        secrets.delete("llm:anthropic").unwrap();
        assert_eq!(secrets.get("llm:anthropic").unwrap().as_deref(), Some(KEY));
    }
}
