//! The evaluation's API key: read from one environment variable, kept in memory, handed to
//! PageLamp through a `SecretBackend` of its own.
//!
//! It is never taken as an argument, stored, printed or written: `EvalKey` has no `Debug`,
//! `Display` or `Serialize`, `EvalSecrets` drops what PageLamp asks it to store, and every line
//! and file of the harness goes through `redact` (a provider's error message could repeat the
//! key it was sent).

use std::sync::Arc;

use pagelamp_core::secrets::SecretBackend;
use pagelamp_llm::ProviderProfile;
use pagelamp_llm::profile::presets;

/// The only place the key is read from.
pub const KEY_VARIABLE: &str = "PAGELAMP_EVAL_KEY";

/// What a redacted key looks like.
const REDACTED: &str = "[key]";

/// A shorter key could be a word of the results themselves, and cutting it out would spoil them.
const MIN_KEY_CHARS: usize = 16;

/// The fewest characters after the prefix in the keys of the providers PageLamp knows.
const MIN_AFTER_PREFIX: usize = 35;

/// Credentials that start like an Anthropic key and aren't one: sign-in and session tokens.
const NOT_API_KEYS: [&str; 3] = ["sk-ant-oat", "sk-ant-ort", "sk-ant-sid"];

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

    /// Why the key can't be used at all (`None`: it can, or there is none).
    pub fn too_short(&self) -> Option<String> {
        let key = self.0.as_deref()?;
        (key.chars().count() < MIN_KEY_CHARS).then(|| {
            format!(
                "the value of {KEY_VARIABLE} has fewer than {MIN_KEY_CHARS} characters: it \
                 couldn't be told from the words of the results. Nothing was sent."
            )
        })
    }

    /// Why the key isn't one of `preset`'s: something else stored by mistake (a password, or
    /// another provider's key) must never be sent.
    pub fn problem(&self, preset: &ProviderProfile) -> Option<String> {
        let key = self.0.as_deref()?;
        if let Some(short) = self.too_short() {
            return Some(short);
        }
        // Nobody knows what the keys of a server of one's own look like.
        if preset.key_hints.is_empty() {
            return None;
        }
        // The longest matching prefix tells the provider: "sk-ant-" isn't OpenAI's "sk-".
        let (owner, prefix) = presets()
            .iter()
            .flat_map(|p| p.key_hints.iter().map(move |hint| (p, hint)))
            .filter(|(_, hint)| key.starts_with(hint.as_str()))
            .max_by_key(|(_, hint)| hint.len())
            .unzip();
        let rest = prefix.map_or("", |prefix| &key[prefix.len()..]);
        let is_key = owner.is_some_and(|owner| owner.id == preset.id)
            && rest.len() >= MIN_AFTER_PREFIX
            && rest.bytes().all(is_key_byte)
            && !NOT_API_KEYS.iter().any(|token| key.starts_with(token));
        (!is_key).then(|| {
            format!(
                "the value of {KEY_VARIABLE} isn't an API key of {}: those start with {} and are \
                 long. Nothing was sent. Store the key again (tools/eval/README.md, \"Run it\").",
                preset.display_name,
                preset.key_hints.join(" or ")
            )
        })
    }

    /// `text` without the key.
    pub fn redact(&self, text: &str) -> String {
        match &self.0 {
            Some(key) => text.replace(key.as_str(), REDACTED),
            None => text.to_string(),
        }
    }
}

fn is_key_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

/// Whether `text` holds what starts like a known provider's key and goes on like one.
pub fn starts_like_a_key(text: &str) -> bool {
    let mut words = text.split(|c: char| !u8::try_from(c).is_ok_and(is_key_byte));
    words.any(|word| {
        word.len() >= MIN_KEY_CHARS
            && presets()
                .iter()
                .flat_map(|preset| &preset.key_hints)
                .any(|hint| word.starts_with(hint.as_str()))
    })
}

/// Whether `text` holds a long run of letters and digits, as keys without a known prefix do.
pub fn has_a_long_token(text: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric()).any(|run| {
        run.len() >= 32
            && run.bytes().any(|b| b.is_ascii_digit())
            && run.bytes().any(|b| b.is_ascii_alphabetic())
    })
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

    /// A key that is a word of the results ("none", in the names of five outlines) would be cut
    /// out of them too.
    #[test]
    fn a_key_too_short_to_cut_out_safely_is_refused_without_repeating_it() {
        for short in ["x", "none", "exam_period", "fifteen-letters"] {
            let why = EvalKey::new(short).too_short().expect(short);
            assert!(!why.contains(&format!(" {short} ")), "{why}");
        }
        assert_eq!(EvalKey::new(KEY).too_short(), None);
        assert_eq!(EvalKey::default().too_short(), None);
    }

    #[test]
    fn only_a_provider_s_own_key_is_sent_to_it() {
        let problem = |preset: &str, key: &str| {
            let preset = pagelamp_llm::profile::preset(preset).unwrap();
            let why = EvalKey::new(key).problem(preset);
            if let Some(why) = &why {
                assert!(!why.contains(key), "{why}");
            }
            why.is_some()
        };
        let long = "0aZ_-".repeat(8);
        for (preset, prefix) in [
            ("anthropic", "sk-ant-api03-"),
            ("anthropic", "sk-ant-usr-"),
            ("openai", "sk-proj-"),
            ("openai", "sk-"),
            ("gemini", "AIza"),
            ("openrouter", "sk-or-v1-"),
        ] {
            assert!(!problem(preset, &format!("{prefix}{long}")), "{prefix}");
            // A password, a fragment, a key with something else pasted behind it.
            assert!(problem(preset, "correct horse battery staple"), "{preset}");
            assert!(problem(preset, &format!("{prefix}0123456789")), "{prefix}");
            assert!(
                problem(preset, &format!("{prefix}{long} {long}")),
                "{prefix}"
            );
        }
        // Another provider's key, and what isn't an API key.
        for (preset, prefix) in [
            ("openai", "sk-ant-api03-"),
            ("openai", "sk-or-v1-"),
            ("openrouter", "sk-proj-"),
            ("anthropic", "AIza"),
            ("anthropic", "sk-ant-oat01-"),
            ("anthropic", "sk-ant-sid01-"),
        ] {
            assert!(problem(preset, &format!("{prefix}{long}")), "{prefix}");
        }
        // A server of one's own: any key but a short one.
        assert!(!problem("custom", "any words of some length"));
        assert!(problem("custom", "none"));
    }

    #[test]
    fn what_looks_like_a_key_is_noticed() {
        for like in [
            KEY,
            "https://api.example.com/AIza0123456789012345",
            "a=sk-or-v1-0123456789",
        ] {
            assert!(starts_like_a_key(like), "{like}");
        }
        assert!(has_a_long_token("0123456789abcdef0123456789abcdef"));
        for fine in [
            "claude-haiku-4-5-20251001",
            "meta-llama/llama-3.3-70b-instruct:free",
            "sk-1",
        ] {
            assert!(
                !starts_like_a_key(fine) && !has_a_long_token(fine),
                "{fine}"
            );
        }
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
