// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The setup screen that asks where sync goes: the database, its token, the
//! name of this machine and the accounts to send.

use aekit::tui::ratatui::crossterm::event::KeyCode;
use aekit::tui::ratatui::style::{Modifier, Style};
use aekit::tui::ratatui::text::{Line, Span};

use super::{accent, dim, ok, warn};
use crate::sync_cmd::SyncChoice;

const NO_ACCOUNT: &str = "Choose at least one account.";
const NO_ACCOUNTS_YET: &str =
    "No account has usage yet. Run aetop once, then run aetop setup again.";
const TESTING: &str = "Testing the database...";
/// The accounts on screen at once.
const SHOWN_ACCOUNTS: usize = 4;
/// The characters shown of a value, its end first.
const VALUE_WIDTH: usize = 60;
/// The most stars a token shows, so its length stays private.
const MAX_STARS: usize = 12;

const URL: usize = 0;
const TOKEN: usize = 1;
const NAME: usize = 2;
const FIELDS: [(&str, &str); 3] = [
    ("Database URL", "libsql://my-db.turso.io"),
    ("Token", "from `turso db tokens create`"),
    ("Machine name", "optional, seen by your other machines"),
];

struct Account {
    key: String,
    label: String,
    on: bool,
}

/// What a key asks of the wizard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Answer {
    Stay,
    Back,
    Test,
}

pub(super) struct SyncForm {
    values: [String; FIELDS.len()],
    accounts: Vec<Account>,
    /// The field, then the account, the keys act on.
    cursor: usize,
    /// The database the token of an earlier setup is for. Another one needs
    /// its own token.
    token_is_for: Option<String>,
    problem: Option<String>,
    testing: bool,
}

impl SyncForm {
    /// Starts from `now`, the choice in use. `accounts` are the keys and the
    /// labels of the accounts with usage. One alone starts chosen.
    pub(super) fn new(now: SyncChoice, accounts: Vec<(String, String)>, has_token: bool) -> Self {
        let alone = accounts.len() == 1;
        let accounts = accounts
            .into_iter()
            .map(|(key, label)| Account {
                on: alone || now.accounts.contains(&key),
                key,
                label,
            })
            .collect();
        Self {
            token_is_for: has_token.then(|| now.remote.clone()),
            values: [now.remote, now.token, now.name],
            accounts,
            cursor: URL,
            problem: None,
            testing: false,
        }
    }

    fn has_token(&self) -> bool {
        self.token_is_for.as_deref() == Some(self.values[URL].trim())
    }

    pub(super) fn choice(&self) -> SyncChoice {
        let value = |field: usize| self.values[field].trim().to_string();
        let chosen = self.accounts.iter().filter(|a| a.on);
        SyncChoice {
            remote: value(URL),
            token: value(TOKEN),
            name: value(NAME),
            accounts: chosen.map(|a| a.key.clone()).collect(),
        }
    }

    pub(super) fn key(&mut self, code: KeyCode) -> Answer {
        self.problem = None;
        let last = FIELDS.len() + self.accounts.len() - 1;
        match code {
            KeyCode::Esc => return Answer::Back,
            KeyCode::Enter => return self.submit(),
            KeyCode::Up | KeyCode::BackTab => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down | KeyCode::Tab => self.cursor = (self.cursor + 1).min(last),
            _ => self.edit(code),
        }
        Answer::Stay
    }

    fn edit(&mut self, code: KeyCode) {
        if let Some(value) = self.values.get_mut(self.cursor) {
            match code {
                KeyCode::Char(c) => value.push(c),
                KeyCode::Backspace => {
                    value.pop();
                }
                _ => {}
            }
        } else if code == KeyCode::Char(' ') {
            let account = self.accounts.get_mut(self.cursor - FIELDS.len());
            if let Some(account) = account {
                account.on = !account.on;
            }
        }
    }

    fn submit(&mut self) -> Answer {
        let choice = self.choice();
        let empty = |field: usize| Some((field, format!("{} is empty.", FIELDS[field].0)));
        let missing = if choice.remote.is_empty() {
            empty(URL)
        } else if choice.token.is_empty() && !self.has_token() {
            empty(TOKEN)
        } else if self.accounts.is_empty() {
            Some((self.cursor, NO_ACCOUNTS_YET.to_string()))
        } else if choice.accounts.is_empty() {
            Some((FIELDS.len(), NO_ACCOUNT.to_string()))
        } else {
            None
        };
        self.testing = missing.is_none();
        if let Some((at, problem)) = missing {
            self.cursor = at;
            self.problem = Some(problem);
        }
        if self.testing {
            Answer::Test
        } else {
            Answer::Stay
        }
    }

    /// Takes the result of the test. True when the wizard can go on.
    pub(super) fn tested(&mut self, result: Result<(), String>) -> bool {
        self.testing = false;
        self.problem = result.err();
        self.problem.is_none()
    }

    fn shown(&self, field: usize) -> String {
        let value = &self.values[field];
        if field == TOKEN {
            return "*".repeat(value.chars().count().min(MAX_STARS));
        }
        let hidden = value.chars().count().saturating_sub(VALUE_WIDTH);
        value.chars().skip(hidden).collect()
    }

    pub(super) fn lines(&self) -> Vec<Line<'static>> {
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let mut lines = vec![
            Line::styled("Where does sync go?", bold),
            Line::styled(
                "Sends models, times, tokens and costs. Account and repo leave as hashes, prompts never.",
                dim(),
            ),
            Line::raw(""),
        ];
        for (field, (label, hint)) in FIELDS.iter().enumerate() {
            let here = field == self.cursor;
            let value = self.shown(field);
            let hint = match field {
                TOKEN if self.has_token() => "saved, type to replace it",
                _ => hint,
            };
            let mut spans = vec![
                Span::raw(pointer(here)),
                Span::styled(format!("{label:<14}"), if here { bold } else { dim() }),
            ];
            let empty = value.is_empty();
            spans.push(Span::raw(value));
            if here {
                spans.push(Span::styled("\u{2588}", accent()));
            }
            if empty {
                spans.push(Span::styled(format!(" {hint}"), dim()));
            }
            lines.push(Line::from(spans));
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled("Accounts to send", bold));
        let at = self.cursor.saturating_sub(FIELDS.len());
        let first = (at + 1).saturating_sub(SHOWN_ACCOUNTS);
        let page = self.accounts.iter().enumerate();
        for (i, account) in page.skip(first).take(SHOWN_ACCOUNTS) {
            let mark = if account.on { "[x]" } else { "[ ]" };
            lines.push(Line::from(vec![
                Span::raw(pointer(i + FIELDS.len() == self.cursor)),
                Span::styled(mark, ok()),
                Span::raw(format!(" {}", account.label)),
            ]));
        }
        if self.accounts.is_empty() {
            lines.push(Line::styled(format!("  {NO_ACCOUNTS_YET}"), dim()));
        }
        if self.testing {
            lines.push(Line::styled(TESTING, accent()));
        } else if let Some(problem) = &self.problem {
            lines.push(Line::styled(problem.clone(), warn()));
        }
        lines
    }
}

fn pointer(here: bool) -> &'static str {
    if here {
        "> "
    } else {
        "  "
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REMOTE: &str = "libsql://my-db.turso.io";

    fn accounts(keys: &[&str]) -> Vec<(String, String)> {
        let pair = |key: &&str| ((*key).to_string(), format!("name of {key}"));
        keys.iter().map(pair).collect()
    }

    fn form(keys: &[&str]) -> SyncForm {
        SyncForm::new(SyncChoice::default(), accounts(keys), false)
    }

    fn write(form: &mut SyncForm, text: &str) {
        for c in text.chars() {
            assert_eq!(form.key(KeyCode::Char(c)), Answer::Stay);
        }
    }

    fn text(form: &SyncForm) -> String {
        let lines: Vec<String> = form.lines().iter().map(ToString::to_string).collect();
        lines.join("\n")
    }

    #[test]
    fn the_answers_become_the_choice_and_the_token_never_shows() {
        // Arrange
        let mut form = form(&["a", "b"]);
        // Act
        for value in [REMOTE, "secret-q-b", "my laptop"] {
            write(&mut form, value);
            form.key(KeyCode::Down);
        }
        form.key(KeyCode::Down);
        form.key(KeyCode::Char(' '));
        let shown = text(&form);
        let answer = form.key(KeyCode::Enter);
        // Assert
        assert_eq!(answer, Answer::Test);
        let expected = SyncChoice {
            remote: REMOTE.to_string(),
            token: "secret-q-b".to_string(),
            name: "my laptop".to_string(),
            accounts: vec!["b".to_string()],
        };
        assert_eq!(form.choice(), expected);
        assert!(!shown.contains("secret"), "{shown}");
        assert!(shown.contains("> [x] name of b"), "{shown}");
        assert!(text(&form).contains(TESTING));
    }

    #[test]
    fn a_missing_answer_is_named_and_nothing_is_tested() {
        let mut form = form(&["a", "b"]);
        let mut problems = Vec::new();
        for value in [REMOTE, "secret"] {
            assert_eq!(form.key(KeyCode::Enter), Answer::Stay);
            problems.push(form.problem.clone().unwrap());
            write(&mut form, value);
        }
        assert_eq!(form.key(KeyCode::Enter), Answer::Stay);
        problems.push(form.problem.clone().unwrap());
        assert_eq!(form.cursor, FIELDS.len());

        assert_eq!(
            problems,
            ["Database URL is empty.", "Token is empty.", NO_ACCOUNT]
        );
    }

    #[test]
    fn a_failed_test_stays_on_the_form_and_says_why() {
        let mut form = form(&["a"]);

        assert!(!form.tested(Err("the token was refused".to_string())));

        assert!(text(&form).contains("the token was refused"));
        assert!(form.tested(Ok(())));
    }

    #[test]
    fn an_earlier_setup_fills_the_form_and_its_token_can_stay() {
        let now = SyncChoice {
            remote: REMOTE.to_string(),
            accounts: vec!["b".to_string()],
            ..SyncChoice::default()
        };
        let mut form = SyncForm::new(now.clone(), accounts(&["a", "b"]), true);

        assert_eq!(form.key(KeyCode::Enter), Answer::Test);
        assert_eq!(form.choice(), now);
        form.key(KeyCode::Char('x'));
        assert_eq!(form.key(KeyCode::Enter), Answer::Stay);
        assert_eq!(form.problem.as_deref(), Some("Token is empty."));
    }

    #[test]
    fn a_long_account_list_scrolls_with_the_cursor() {
        let mut form = form(&["a", "b", "c", "d", "e", "f"]);
        for _ in 0..FIELDS.len() + 5 {
            form.key(KeyCode::Down);
        }
        let shown = text(&form);
        assert!(shown.contains("> [ ] name of f"), "{shown}");
        assert!(!shown.contains("name of a"), "{shown}");
    }

    #[test]
    fn without_accounts_the_form_says_what_to_do() {
        let mut form = form(&[]);
        form.key(KeyCode::Down);
        assert!(text(&form).contains(NO_ACCOUNTS_YET));
        assert_eq!(form.key(KeyCode::Esc), Answer::Back);
    }
}
