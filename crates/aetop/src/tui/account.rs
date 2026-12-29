// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Which account the view shows. Usage events carry an account key, and the
//! totals, the chart and the budget panel all read the events of one account,
//! so a second login does not add to the first one's numbers. Codex names no
//! account, so with one login its events are shown beside those of the login.

use crate::account::UNKNOWN_ACCOUNT;
use crate::account_store::header_label;
use crate::util::store::Connection;
use crate::{ToolInvocationEvent, UsageEvent};

/// The header text when every account is shown.
const ALL_ACCOUNTS: &str = "all accounts";

/// What the user picked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum AccountSel {
    /// Every account while at most one has a name, else the newest named one.
    #[default]
    Latest,
    Key(String),
    All,
}

/// What the picked account resolved to, for the header and the cycle key.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccountsView {
    /// The key whose events are shown, `None` for all accounts.
    pub key: Option<String>,
    /// The name for the header, empty when the store holds no events. An
    /// unnamed email account shows its full address.
    pub shown: String,
    /// The header name with an unnamed email account cut to its domain, for
    /// screenshots. Equal to `shown` for every other account.
    pub masked: String,
    /// Every account with events as `(key, name)`, newest activity first.
    pub choices: Vec<(String, String)>,
    /// The account whose plan limits apply: `key`, or the one login shown with
    /// events that name no account.
    pub login: Option<String>,
}

impl AccountsView {
    /// The header name, masked or not.
    pub fn label(&self, mask: bool) -> &str {
        if mask {
            &self.masked
        } else {
            &self.shown
        }
    }
}

impl AccountSel {
    /// The key to show among `choices`, `None` for all of them.
    pub fn resolve(&self, choices: &[(String, String)]) -> Option<String> {
        let has = |k: &str| choices.iter().any(|(c, _)| c == k);
        match self {
            AccountSel::All => None,
            AccountSel::Key(k) if has(k) => Some(k.clone()),
            _ if choices.len() == 1 => Some(choices[0].0.clone()),
            _ => {
                let mut named = named(choices);
                let newest = named.next();
                newest.filter(|_| named.next().is_some())
            }
        }
    }

    fn login(&self, key: Option<&String>, choices: &[(String, String)]) -> Option<String> {
        match self {
            AccountSel::All => None,
            _ => key.cloned().or_else(|| named(choices).next()),
        }
    }

    /// The next pick of the cycle key: each account in turn, then all of them,
    /// then back to the newest. With one account there is nothing to cycle.
    pub fn next(&self, shown: Option<&str>, choices: &[(String, String)]) -> AccountSel {
        if choices.len() < 2 {
            return self.clone();
        }
        let Some(current) = shown else {
            return self.first(choices);
        };
        match choices.iter().position(|(k, _)| k == current) {
            Some(i) if i + 1 < choices.len() => AccountSel::Key(choices[i + 1].0.clone()),
            _ if AccountSel::Latest.resolve(choices).is_none() => AccountSel::Latest,
            _ => AccountSel::All,
        }
    }

    /// The first pick after all accounts. When the default shows them all, it
    /// is the newest account.
    fn first(&self, choices: &[(String, String)]) -> AccountSel {
        match (AccountSel::Latest.resolve(choices), choices.first()) {
            (None, Some((key, _))) => AccountSel::Key(key.clone()),
            _ => AccountSel::Latest,
        }
    }

    /// The all accounts key: all, or back to the newest.
    pub fn toggle_all(&self, choices: &[(String, String)]) -> AccountSel {
        let default_is_all = AccountSel::Latest.resolve(choices).is_none();
        match self {
            AccountSel::All => self.first(choices),
            AccountSel::Latest if default_is_all => self.first(choices),
            _ if default_is_all => AccountSel::Latest,
            _ => AccountSel::All,
        }
    }
}

/// The keys of the accounts with a name, newest activity first.
fn named(choices: &[(String, String)]) -> impl Iterator<Item = String> + '_ {
    let keys = choices.iter().map(|(k, _)| k);
    keys.filter(|k| *k != UNKNOWN_ACCOUNT).cloned()
}

/// Resolves `sel` against the accounts in the store.
pub fn view(conn: &Connection, sel: &AccountSel) -> Result<AccountsView, String> {
    let choices: Vec<(String, String)> = crate::account_store::accounts(conn)?
        .into_iter()
        .map(|a| (a.key, a.name))
        .collect();
    let key = sel.resolve(&choices);
    let (shown, masked) = match (&key, choices.is_empty()) {
        (_, true) => (String::new(), String::new()),
        (None, _) => (ALL_ACCOUNTS.to_string(), ALL_ACCOUNTS.to_string()),
        (Some(k), _) => {
            let name = crate::account_store::display(&choices, k);
            let masked = header_label(k, &name, &choices);
            (name, masked)
        }
    };
    Ok(AccountsView {
        login: sel.login(key.as_ref(), &choices),
        key,
        shown,
        masked,
        choices,
    })
}

/// Drops the events of other accounts. `None` keeps everything.
pub fn keep(events: &mut Vec<UsageEvent>, key: Option<&str>) {
    if let Some(key) = key {
        events.retain(|e| e.account == key);
    }
}

/// Drops the tool events of other accounts. `None` keeps everything.
pub fn keep_tools(events: &mut Vec<ToolInvocationEvent>, key: Option<&str>) {
    if let Some(key) = key {
        events.retain(|e| e.account == key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choices() -> Vec<(String, String)> {
        [("work", "Work"), ("home", "home"), ("unknown", "unknown")]
            .map(|(k, n)| (k.to_string(), n.to_string()))
            .to_vec()
    }

    #[test]
    fn the_view_label_is_the_full_email_unless_the_mask_is_on() {
        let view = AccountsView {
            shown: "dev@example.com".into(),
            masked: "example".into(),
            ..AccountsView::default()
        };

        assert_eq!(view.label(false), "dev@example.com");
        assert_eq!(view.label(true), "example");
    }

    #[test]
    fn the_newest_of_several_logins_is_the_default_and_unknown_never_wins_it() {
        assert_eq!(
            AccountSel::Latest.resolve(&choices()).as_deref(),
            Some("work")
        );
        let only_unknown = &choices()[2..];
        assert_eq!(
            AccountSel::Latest.resolve(only_unknown).as_deref(),
            Some("unknown")
        );
        let lead_unknown = [choices()[2].clone(), choices()[1].clone()];
        assert_eq!(
            AccountSel::Latest.resolve(&lead_unknown),
            None,
            "one login and Codex are shown together"
        );
        let login = |sel: AccountSel| sel.login(None, &lead_unknown);
        assert_eq!(login(AccountSel::Latest).as_deref(), Some("home"));
        assert_eq!(login(AccountSel::All), None);
    }

    #[test]
    fn with_one_login_and_codex_the_cycle_and_the_all_key_reach_every_view() {
        let c = [choices()[2].clone(), choices()[1].clone()];
        let mut sel = AccountSel::Latest;
        let mut seen = Vec::new();
        for _ in 0..4 {
            let shown = sel.resolve(&c);
            sel = sel.next(shown.as_deref(), &c);
            seen.push(shown);
        }
        let key = |k: &str| Some(k.to_string());
        assert_eq!(seen, [None, key("unknown"), key("home"), None]);
        let one = AccountSel::Latest.toggle_all(&c);
        assert_eq!(one, AccountSel::Key("unknown".into()));
        assert_eq!(one.toggle_all(&c), AccountSel::Latest);
    }

    #[test]
    fn a_picked_key_that_vanished_falls_back_to_the_newest() {
        assert_eq!(
            AccountSel::Key("home".into())
                .resolve(&choices())
                .as_deref(),
            Some("home")
        );
        assert_eq!(
            AccountSel::Key("gone".into())
                .resolve(&choices())
                .as_deref(),
            Some("work")
        );
        assert_eq!(AccountSel::All.resolve(&choices()), None);
    }

    #[test]
    fn the_cycle_visits_each_account_then_all_then_the_newest() {
        let c = choices();
        let mut sel = AccountSel::Latest;
        let mut seen = Vec::new();
        for _ in 0..4 {
            let shown = sel.resolve(&c);
            seen.push(shown.clone());
            sel = sel.next(shown.as_deref(), &c);
        }
        assert_eq!(
            seen,
            [
                Some("work".to_string()),
                Some("home".to_string()),
                Some("unknown".to_string()),
                None
            ]
        );
        assert_eq!(sel, AccountSel::Latest);
        assert_eq!(
            AccountSel::Latest.next(Some("work"), &c[..1]),
            AccountSel::Latest
        );
    }

    #[test]
    fn the_all_key_toggles_between_all_and_the_newest() {
        assert_eq!(AccountSel::Latest.toggle_all(&choices()), AccountSel::All);
        assert_eq!(
            AccountSel::Key("home".into()).toggle_all(&choices()),
            AccountSel::All
        );
        assert_eq!(AccountSel::All.toggle_all(&choices()), AccountSel::Latest);
    }

    #[test]
    fn keep_filters_to_one_account_or_none() {
        let event = |a: &str| UsageEvent {
            account: a.to_string(),
            ..UsageEvent::default()
        };
        let mut events = vec![event("a"), event("b"), event("a")];
        keep(&mut events, None);
        assert_eq!(events.len(), 3);
        keep(&mut events, Some("a"));
        assert_eq!(events.len(), 2);
    }
}
