//! The Claude account behind each profile: Gentle Shell's
//! `claude-profile-accounts.json` in the agent home (version 1: `accounts`,
//! name → token, and `bindings`, profile → account name). Only the account
//! names and the bindings are read: each token is skipped while parsing, so
//! it is never kept, formatted or logged. `default` is Claude Code's own
//! sign-in and needs no entry in `accounts`.

use std::fmt;

use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::{Map, Value};

pub const CLAUDE_ACCOUNTS_FILE: &str = "claude-profile-accounts.json";

/// The account a profile without its own uses: Claude Code's sign-in.
pub const DEFAULT_ACCOUNT: &str = "default";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClaudeAccounts {
    /// `default` first, then the configured accounts in the file's order.
    names: Vec<String>,
    /// (profile, account) in the file's order.
    bindings: Vec<(String, String)>,
}

impl ClaudeAccounts {
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// The account `profile` is bound to, if the file binds it.
    pub fn account_for(&self, profile: &str) -> Option<&str> {
        self.bindings
            .iter()
            .find(|(p, _)| p == profile)
            .map(|(_, account)| account.as_str())
    }

    /// `account` is `default` or has an entry in `accounts`.
    pub fn is_configured(&self, account: &str) -> bool {
        self.names.iter().any(|name| name == account)
    }

    /// The profiles bound to `account`, in the file's order.
    fn profiles_of<'a>(&'a self, account: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.bindings
            .iter()
            .filter(move |(_, a)| a == account)
            .map(|(profile, _)| profile.as_str())
    }

    /// Each account with the profiles bound to it, for one line:
    /// `default (personal), work (work, review), side`.
    pub fn summary(&self) -> String {
        self.names
            .iter()
            .map(|name| {
                let profiles: Vec<&str> = self.profiles_of(name).collect();
                if profiles.is_empty() {
                    name.clone()
                } else {
                    format!("{name} ({})", profiles.join(", "))
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Why the file could not be used. Carries no text from the file, so it is
/// safe to show and log; the screen puts it in words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountsProblem {
    /// It exists but could not be read.
    Unreadable,
    /// Not JSON, or not the version 1 shape.
    Malformed,
    /// A `version` other than 1.
    UnsupportedVersion(u64),
}

#[derive(Deserialize)]
struct Raw {
    version: u64,
    #[serde(default)]
    accounts: AccountNames,
    #[serde(default)]
    bindings: Map<String, Value>,
}

/// The keys of `accounts`; every value (a token) is skipped unread.
#[derive(Default)]
struct AccountNames(Vec<String>);

impl<'de> Deserialize<'de> for AccountNames {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Keys;
        impl<'de> Visitor<'de> for Keys {
            type Value = AccountNames;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of accounts")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<AccountNames, A::Error> {
                let mut names = Vec::new();
                while let Some(name) = map.next_key::<String>()? {
                    map.next_value::<IgnoredAny>()?;
                    names.push(name);
                }
                Ok(AccountNames(names))
            }
        }
        deserializer.deserialize_map(Keys)
    }
}

/// Parse `claude-profile-accounts.json`. Bindings to anything but a
/// non-empty account name are left out.
pub fn parse_claude_accounts(text: &str) -> Result<ClaudeAccounts, AccountsProblem> {
    let raw: Raw = serde_json::from_str(text).map_err(|_| AccountsProblem::Malformed)?;
    if raw.version != 1 {
        return Err(AccountsProblem::UnsupportedVersion(raw.version));
    }
    let mut names = vec![DEFAULT_ACCOUNT.to_string()];
    for name in raw.accounts.0 {
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    let bindings = raw
        .bindings
        .into_iter()
        .filter_map(|(profile, account)| match account {
            Value::String(account) if !account.is_empty() => Some((profile, account)),
            _ => None,
        })
        .collect();
    Ok(ClaudeAccounts { names, bindings })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "sk-ant-oat01-SECRET";

    #[test]
    fn keeps_names_and_bindings_and_never_the_tokens() {
        let text = format!(
            r#"{{"version":1,"accounts":{{"work":"{TOKEN}","side":{{"token":"{TOKEN}"}}}},
               "bindings":{{"profile-personal":"default","profile-work":"work"}}}}"#
        );
        let accounts = parse_claude_accounts(&text).unwrap();
        assert_eq!(accounts.names(), ["default", "work", "side"]);
        assert_eq!(accounts.account_for("profile-work"), Some("work"));
        assert_eq!(accounts.account_for("profile-personal"), Some("default"));
        assert_eq!(accounts.account_for("unbound"), None);
        assert_eq!(
            accounts.summary(),
            "default (profile-personal), work (profile-work), side"
        );
        assert!(!format!("{accounts:?}").contains("SECRET"));
    }

    #[test]
    fn default_is_implicit_and_never_listed_twice() {
        let accounts =
            parse_claude_accounts(r#"{"version":1,"accounts":{"default":"t","work":"t"}}"#)
                .unwrap();
        assert_eq!(accounts.names(), ["default", "work"]);
        let bare = parse_claude_accounts(r#"{"version":1}"#).unwrap();
        assert_eq!(bare.names(), ["default"]);
        assert!(bare.is_configured("default"));
        assert_eq!(bare.account_for("anything"), None);
    }

    #[test]
    fn a_binding_to_an_unknown_account_is_kept_but_not_configured() {
        let accounts = parse_claude_accounts(
            r#"{"version":1,"accounts":{},"bindings":{"a":"gone","b":"","c":7,"d":null}}"#,
        )
        .unwrap();
        assert_eq!(accounts.account_for("a"), Some("gone"));
        assert!(!accounts.is_configured("gone"));
        assert_eq!(accounts.account_for("b"), None);
        assert_eq!(accounts.account_for("c"), None);
        assert_eq!(accounts.account_for("d"), None);
    }

    #[test]
    fn malformed_and_other_versions_say_nothing_from_the_file() {
        for text in [
            "",
            "not json",
            "[]",
            r#"{"accounts":{"work":"t"}}"#,
            r#"{"version":"1"}"#,
            r#"{"version":1,"accounts":["work"]}"#,
            r#"{"version":1,"bindings":"work"}"#,
            &format!(r#"{{"version":1,"accounts":{{"work":"{TOKEN}"}}"#),
        ] {
            assert_eq!(
                parse_claude_accounts(text),
                Err(AccountsProblem::Malformed),
                "{text}"
            );
        }
        assert_eq!(
            parse_claude_accounts(r#"{"version":2,"accounts":{"work":"t"}}"#),
            Err(AccountsProblem::UnsupportedVersion(2))
        );
    }
}
