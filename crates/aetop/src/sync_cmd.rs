// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! `aetop sync`: runs the `aetop-sync` commands on this machine's usage data,
//! with the settings kept in `config.json` under `sync.*`. Sync stays off
//! until `sync.remote` is set and `sync.enabled` is true, and no transport is
//! built before then.

use crate::config;
use crate::http::{self, Redirects, SchemePolicy};
use crate::run::Paths;
use crate::util::store::Connection;
use aetop_sync::cli::{run, Context, EXIT_OK};
use aetop_sync::session::TransportFactory;
use aetop_sync::settings::{Settings, SettingsStore};
use aetop_sync::sync_cmd::LastRun;
use aetop_sync::token::Token;
use aetop_sync::transport::{HttpTransport, Transport};
use serde_json::Value;
use std::io::{BufRead, Write};
use std::path::Path;

const REMOTE_KEY: &str = "sync.remote";
const ENABLED_KEY: &str = "sync.enabled";
const ACCOUNTS_KEY: &str = "sync.accounts";
const NAME_KEY: &str = "sync.name";
const TOKEN_ENV_KEY: &str = "sync.tokenEnv";
const RESET_WATERMARK_KEY: &str = "sync.resetWatermark";
const PLAIN_HTTP: &str = "http://";

/// The streams a command reads and writes.
pub(crate) struct Io<'a> {
    pub(crate) input: &'a mut dyn BufRead,
    pub(crate) out: &'a mut dyn Write,
    pub(crate) err: &'a mut dyn Write,
}

/// Runs `aetop sync <args>` against the real remote. The answer goes to
/// stdout as it is produced, so a question is shown before it is read; a
/// failure comes back as the text for stderr.
pub fn run_from_command_line(paths: &Paths, args: &[String]) -> Result<String, String> {
    let mut err = Vec::new();
    let io = Io {
        input: &mut std::io::stdin().lock(),
        out: &mut std::io::stdout(),
        err: &mut err,
    };
    match run_with(paths, args, &remote_transport, io) {
        EXIT_OK => keep_token(paths, args, &|name| std::env::var(name).ok()),
        _ => Err(String::from_utf8_lossy(&err).trim_end().to_string()),
    }
}

pub(crate) fn remote_transport(remote: &str, token: Token) -> Result<Box<dyn Transport>, String> {
    let agent = agent_for(remote, http::proxy_from_process_env())?;
    let transport = HttpTransport::new(agent, remote, token).map_err(|e| e.to_string())?;
    Ok(Box::new(transport) as Box<dyn Transport>)
}

/// After `enable`, saves the token of this shell for the background service.
/// After `disable`, deletes it. Returns the line that says so.
fn keep_token(
    paths: &Paths,
    args: &[String],
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<String, String> {
    if args.iter().any(|a| a == "--help") {
        return Ok(String::new());
    }
    match args.first().map(String::as_str) {
        Some("enable") => {
            let settings = ConfigSettings { home: &paths.home }.load()?;
            let Some(token) = env(&settings.token_env).filter(|t| !t.trim().is_empty()) else {
                return Ok(format!(
                    "{} is not set, so no token was saved. Set it and run this again for automatic sync.",
                    settings.token_env
                ));
            };
            crate::auto_sync::save_token(paths, &token)?;
            let minutes = crate::config::sync_interval_minutes(&paths.home);
            Ok(format!(
                "Saved the token to {}, readable only by you. The background service syncs every {minutes} minutes.",
                crate::auto_sync::token_path(paths).display()
            ))
        }
        Some("disable") if crate::auto_sync::forget_token(paths)? => {
            Ok("Deleted the saved token.".to_string())
        }
        _ => Ok(String::new()),
    }
}

/// Whether sync is turned on.
pub(crate) fn is_on(home: &Path) -> bool {
    ConfigSettings { home }
        .load()
        .is_ok_and(|s| s.active_remote().is_some())
}

/// How the last sync ended, None while sync is off.
pub(crate) fn last_run(conn: &Connection, home: &Path) -> Option<LastRun> {
    is_on(home).then(|| aetop_sync::sync_cmd::last_run(conn).unwrap_or_default())
}

/// Sends and receives with nothing printed, for the background service.
pub(crate) fn run_quietly(paths: &Paths) -> Result<(), String> {
    let mut err = Vec::new();
    let io = Io {
        input: &mut std::io::empty(),
        out: &mut std::io::sink(),
        err: &mut err,
    };
    match run_with(paths, &["run".to_string()], &remote_transport, io) {
        EXIT_OK => Ok(()),
        _ => Err(String::from_utf8_lossy(&err).trim_end().to_string()),
    }
}

/// What the setup wizard asks about sync.
#[derive(Clone, Default, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct SyncChoice {
    pub(crate) remote: String,
    /// Empty uses the token this machine has.
    pub(crate) token: String,
    /// Empty sends no name.
    pub(crate) name: String,
    pub(crate) accounts: Vec<String>,
}

impl SyncChoice {
    /// The choice in use, without its token.
    pub(crate) fn current(home: &Path) -> Result<Self, String> {
        let settings = ConfigSettings { home }.load()?;
        Ok(Self {
            remote: settings.remote.unwrap_or_default(),
            token: String::new(),
            name: settings.name.unwrap_or_default(),
            accounts: settings.accounts,
        })
    }
}

/// The token of `choice`, else the one this machine has.
fn chosen_token(paths: &Paths, choice: &SyncChoice) -> Option<String> {
    let typed = Some(choice.token.clone()).filter(|t| !t.is_empty());
    typed.or_else(|| known_token(paths))
}

/// The token in the variable the settings name, else the saved one.
pub(crate) fn known_token(paths: &Paths) -> Option<String> {
    let settings = ConfigSettings { home: &paths.home }.load().ok()?;
    let set = std::env::var(settings.token_env).ok();
    set.filter(|t| !t.trim().is_empty())
        .or_else(|| crate::auto_sync::saved_token(paths))
}

/// Connects to the database of `choice` and changes nothing.
pub(crate) fn test_choice(paths: &Paths, choice: &SyncChoice) -> Result<(), String> {
    let env = |_: &str| chosen_token(paths, choice);
    let token_env = Settings::default().token_env;
    aetop_sync::cli::try_remote(&choice.remote, &token_env, &env, &remote_transport)
}

/// Turns sync on with `choice`: the same steps as `aetop sync enable --yes`,
/// then the token file for the background service.
pub(crate) fn enable_choice(
    paths: &Paths,
    choice: &SyncChoice,
    transports: &TransportFactory<'_>,
) -> Result<(), String> {
    let token = chosen_token(paths, choice).ok_or("sync has no token")?;
    let token_env = ConfigSettings { home: &paths.home }.load()?.token_env;
    let mut args: Vec<String> = ["enable", "--yes", "--remote", &choice.remote]
        .map(String::from)
        .to_vec();
    args.extend(["--token-env".to_string(), token_env]);
    args.extend(["--name".to_string(), choice.name.clone()]);
    for account in &choice.accounts {
        args.extend(["--account".to_string(), account.clone()]);
    }
    let mut err = Vec::new();
    let io = Io {
        input: &mut std::io::empty(),
        out: &mut std::io::sink(),
        err: &mut err,
    };
    match run_in(paths, &args, transports, &|_| Some(token.clone()), io) {
        EXIT_OK => crate::auto_sync::save_token(paths, &token),
        _ => Err(String::from_utf8_lossy(&err).trim_end().to_string()),
    }
}

/// The agent for `remote`. Plain http is allowed only because the transport
/// refuses an http remote that is not on this machine before any request, and
/// such a remote never goes through a proxy, so the token stays on this machine.
/// Fails when a proxy is set but does not parse.
fn agent_for(remote: &str, proxy: Option<http::ProxySetting>) -> Result<ureq::Agent, String> {
    let (policy, proxy) = if remote.starts_with(PLAIN_HTTP) {
        (SchemePolicy::LoopbackHttp, None)
    } else {
        (SchemePolicy::HttpsOnly, proxy)
    };
    http::build_agent(policy, proxy, Redirects::Off, http::OVERALL_TIMEOUT)
}

/// [`run_from_command_line`] with the transport and the streams given. The
/// exit code is the command's own.
pub(crate) fn run_with(
    paths: &Paths,
    args: &[String],
    transports: &TransportFactory<'_>,
    io: Io<'_>,
) -> u8 {
    let settings = ConfigSettings { home: &paths.home };
    // The variable wins over the saved file.
    let env = |name: &str| {
        std::env::var(name)
            .ok()
            .or_else(|| token_fallback(paths, &settings, name))
    };
    run_in(paths, args, transports, &env, io)
}

fn run_in(
    paths: &Paths,
    args: &[String],
    transports: &TransportFactory<'_>,
    env: &dyn Fn(&str) -> Option<String>,
    io: Io<'_>,
) -> u8 {
    let settings = ConfigSettings { home: &paths.home };
    let mut ctx = Context {
        data_dir: paths.db.parent().unwrap_or(Path::new(".")).to_path_buf(),
        settings: &settings,
        transports,
        env,
        now: &crate::util::time::now_secs,
        input: io.input,
        out: io.out,
        err: io.err,
    };
    run(args, &mut ctx)
}

/// The saved token, when `name` is the variable that holds the token.
fn token_fallback(paths: &Paths, settings: &ConfigSettings<'_>, name: &str) -> Option<String> {
    let wanted = settings.load().ok()?.token_env;
    (name == wanted)
        .then(|| crate::auto_sync::saved_token(paths))
        .flatten()
}

/// The sync settings, read from and written to `config.json`.
struct ConfigSettings<'a> {
    home: &'a Path,
}

impl ConfigSettings<'_> {
    fn stored(&self, key: &str) -> Result<Option<Value>, String> {
        config::stored_strict(self.home, key).map(|value| value.filter(|v| !v.is_null()))
    }

    fn text(&self, key: &str) -> Result<Option<String>, String> {
        self.stored(key)?
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("{key} in config.json must be text"))
            })
            .transpose()
            .map(|text| text.filter(|t| !t.is_empty()))
    }
}

impl SettingsStore for ConfigSettings<'_> {
    fn load(&self) -> Result<Settings, String> {
        let defaults = Settings::default();
        let accounts = match self.stored(ACCOUNTS_KEY)? {
            None => defaults.accounts,
            Some(value) => serde_json::from_value(value)
                .map_err(|_| format!("{ACCOUNTS_KEY} in config.json must be a list of text"))?,
        };
        let reset_watermark = match self.stored(RESET_WATERMARK_KEY)? {
            None => defaults.reset_watermark,
            Some(value) => value.as_bool().ok_or_else(|| {
                format!("{RESET_WATERMARK_KEY} in config.json must be true or false")
            })?,
        };
        let remote = self.text(REMOTE_KEY)?;
        let enabled = match self.stored(ENABLED_KEY)? {
            None => remote.is_some(),
            Some(value) => value
                .as_bool()
                .ok_or_else(|| format!("{ENABLED_KEY} in config.json must be true or false"))?,
        };
        Ok(Settings {
            remote,
            enabled,
            accounts,
            name: self.text(NAME_KEY)?,
            token_env: self.text(TOKEN_ENV_KEY)?.unwrap_or(defaults.token_env),
            reset_watermark,
        })
    }

    /// Every key lands in one atomic write, so a failure never leaves a
    /// half-written set of settings.
    fn save(&self, settings: &Settings) -> Result<(), String> {
        config::update(self.home, |doc| {
            config::insert(doc, ENABLED_KEY, Value::from(settings.enabled));
            match &settings.remote {
                Some(remote) => config::insert(doc, REMOTE_KEY, Value::from(remote.clone())),
                None => config::remove(doc, REMOTE_KEY),
            }
            config::insert(doc, ACCOUNTS_KEY, Value::from(settings.accounts.clone()));
            match &settings.name {
                Some(name) => config::insert(doc, NAME_KEY, Value::from(name.clone())),
                None => config::remove(doc, NAME_KEY),
            }
            config::insert(doc, TOKEN_ENV_KEY, Value::from(settings.token_env.clone()));
            config::insert(
                doc,
                RESET_WATERMARK_KEY,
                Value::from(settings.reset_watermark),
            );
            Ok(())
        })
    }

    fn clear_reset_watermark(&self, pushed: &Settings) -> Result<(), String> {
        config::update(self.home, |doc| {
            let accounts: Vec<String> = config::lookup(doc, ACCOUNTS_KEY)
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default();
            if accounts == pushed.accounts {
                config::insert(doc, RESET_WATERMARK_KEY, Value::from(false));
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::Paths;
    use aetop_sync::session::TransportFactory;
    use std::cell::Cell;
    use std::io::Cursor;

    const REMOTE: &str = "https://db.example.com";

    #[test]
    fn enable_saves_the_token_of_the_shell_and_disable_deletes_it() {
        let paths = Paths::from_home(&crate::util::scratch_dir("sync-keep-token"));
        std::fs::create_dir_all(paths.db.parent().unwrap()).unwrap();
        let env = |_: &str| Some("secret".to_string());
        let run = |command: &str| keep_token(&paths, &[command.to_string()], &env).unwrap();

        let saved = run("enable");
        let kept = crate::auto_sync::saved_token(&paths);
        let deleted = run("disable");

        assert!(saved.starts_with("Saved the token to "), "{saved}");
        assert!(!saved.contains("secret"), "{saved}");
        assert_eq!(kept.as_deref(), Some("secret"));
        assert_eq!(deleted, "Deleted the saved token.");
        assert_eq!(crate::auto_sync::saved_token(&paths), None);
    }

    #[test]
    fn a_remote_on_this_machine_over_plain_http_is_reached() {
        // Arrange
        let (url, seen) = crate::http::test_server::serve(200, "{}");
        let remote = url.trim_end_matches("/prices.json");

        // Act
        let result = agent_for(remote, None).unwrap().get(&url).call();

        // Assert
        assert!(result.is_ok(), "{result:?}");
        assert!(seen.recv().is_ok());
    }

    #[test]
    fn a_remote_on_this_machine_over_plain_http_ignores_the_proxy() {
        // Arrange
        let (url, seen) = crate::http::test_server::serve(200, "{}");
        let remote = url.trim_end_matches("/prices.json");
        let dead_proxy = http::ProxySetting {
            url: "http://127.0.0.1:9".to_string(),
            no_proxy: Vec::new(),
        };

        // Act
        let result = agent_for(remote, Some(dead_proxy))
            .unwrap()
            .get(&url)
            .call();

        // Assert
        assert!(result.is_ok(), "{result:?}");
        assert!(seen.recv().is_ok());
    }

    #[test]
    fn an_https_remote_gets_an_agent_that_refuses_plain_http() {
        // Arrange
        let (url, seen) = crate::http::test_server::serve(200, "{}");

        // Act
        let result = agent_for(REMOTE, None).unwrap().get(&url).call();

        // Assert
        assert!(
            matches!(result, Err(ureq::Error::RequireHttpsOnly(_))),
            "{result:?}"
        );
        assert!(seen.try_recv().is_err());
    }

    struct Outcome {
        code: u8,
        stdout: String,
        stderr: String,
    }

    /// A home with nothing in it, so `sync.remote` is unset.
    fn paths(tag: &str) -> Paths {
        let home = crate::util::scratch_dir(tag);
        std::fs::create_dir_all(&home).unwrap();
        Paths::from_home(&home)
    }

    /// Runs `aetop sync <args>` with a factory that counts its calls and never
    /// builds a transport.
    fn sync(paths: &Paths, args: &[&str], built: &Cell<usize>) -> Outcome {
        let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        let transports: &TransportFactory<'_> = &|_, _| {
            built.set(built.get() + 1);
            Err("the test builds no transport".to_string())
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut input = Cursor::new(Vec::new());
        let io = Io {
            input: &mut input,
            out: &mut out,
            err: &mut err,
        };
        let code = run_with(paths, &args, transports, io);
        Outcome {
            code,
            stdout: String::from_utf8(out).unwrap(),
            stderr: String::from_utf8(err).unwrap(),
        }
    }

    fn stored(paths: &Paths, key: &str) -> Option<serde_json::Value> {
        crate::config::stored_strict(&paths.home, key).unwrap()
    }

    #[test]
    fn save_writes_every_key_in_one_call() {
        // Arrange
        let paths = paths("sync-save-all");
        let settings = Settings {
            remote: Some(REMOTE.to_string()),
            enabled: true,
            accounts: vec!["a".to_string()],
            name: Some("laptop".to_string()),
            token_env: "TOKEN_VAR".to_string(),
            reset_watermark: true,
        };
        let store = ConfigSettings { home: &paths.home };

        // Act
        let saved = store.save(&settings);

        // Assert
        assert_eq!(saved, Ok(()));
        assert_eq!(stored(&paths, REMOTE_KEY), Some(Value::from(REMOTE)));
        assert_eq!(stored(&paths, ENABLED_KEY), Some(Value::from(true)));
        assert_eq!(stored(&paths, ACCOUNTS_KEY), Some(Value::from(vec!["a"])));
        assert_eq!(
            stored(&paths, TOKEN_ENV_KEY),
            Some(Value::from("TOKEN_VAR"))
        );
        assert_eq!(stored(&paths, NAME_KEY), Some(Value::from("laptop")));
        assert_eq!(stored(&paths, RESET_WATERMARK_KEY), Some(Value::from(true)));
    }

    fn choice(token: &str) -> SyncChoice {
        SyncChoice {
            remote: REMOTE.to_string(),
            token: token.to_string(),
            name: "desk".to_string(),
            accounts: vec!["a".to_string()],
        }
    }

    /// A database that answers every statement with no rows.
    struct Empty;

    impl Transport for Empty {
        fn execute(
            &self,
            statements: &[aetop_sync::transport::Statement],
        ) -> Result<
            Vec<aetop_sync::transport::StatementResult>,
            aetop_sync::transport::TransportError,
        > {
            let empty = || aetop_sync::transport::StatementResult {
                columns: Vec::new(),
                rows: Vec::new(),
                affected_rows: 0,
            };
            Ok(statements.iter().map(|_| empty()).collect())
        }
    }

    #[test]
    fn the_choice_of_the_wizard_saves_the_settings_and_the_token() {
        // Arrange
        let paths = paths("sync-choice");
        std::fs::create_dir_all(paths.db.parent().unwrap()).unwrap();
        // Act
        let saved = enable_choice(&paths, &choice("secret"), &|_, _| Ok(Box::new(Empty)));
        // Assert
        assert_eq!(saved, Ok(()));
        assert!(is_on(&paths.home));
        assert_eq!(SyncChoice::current(&paths.home), Ok(choice("")));
        assert_eq!(
            crate::auto_sync::saved_token(&paths).as_deref(),
            Some("secret")
        );
    }

    #[test]
    fn a_choice_the_database_refuses_saves_nothing() {
        let paths = paths("sync-choice-refused");
        let refuse: &TransportFactory<'_> = &|_, _| Err("refused".to_string());

        let saved = enable_choice(&paths, &choice("secret"), refuse);

        assert!(saved.unwrap_err().contains("refused"));
        assert!(!is_on(&paths.home));
        assert_eq!(crate::auto_sync::saved_token(&paths), None);
    }

    fn pushed_with_reset(accounts: &[&str]) -> Settings {
        Settings {
            remote: Some(REMOTE.to_string()),
            enabled: true,
            accounts: accounts.iter().map(|a| a.to_string()).collect(),
            name: None,
            token_env: "TOKEN_VAR".to_string(),
            reset_watermark: true,
        }
    }

    #[test]
    fn clearing_the_reset_after_a_push_keeps_a_disable_that_ran_during_it() {
        // Arrange
        let paths = paths("sync-clear-keeps-disable");
        let store = ConfigSettings { home: &paths.home };
        let pushed = pushed_with_reset(&["a"]);
        store.save(&pushed).unwrap();
        store
            .save(&Settings {
                enabled: false,
                ..pushed.clone()
            })
            .unwrap();

        // Act
        let cleared = store.clear_reset_watermark(&pushed);

        // Assert
        assert_eq!(cleared, Ok(()));
        assert_eq!(stored(&paths, ENABLED_KEY), Some(Value::from(false)));
        assert_eq!(
            stored(&paths, RESET_WATERMARK_KEY),
            Some(Value::from(false))
        );
    }

    #[test]
    fn clearing_the_reset_keeps_it_when_the_accounts_changed_during_the_push() {
        // Arrange
        let paths = paths("sync-clear-keeps-reset");
        let store = ConfigSettings { home: &paths.home };
        let pushed = pushed_with_reset(&["a"]);
        store.save(&pushed_with_reset(&["a", "b"])).unwrap();

        // Act
        let cleared = store.clear_reset_watermark(&pushed);

        // Assert
        assert_eq!(cleared, Ok(()));
        assert_eq!(stored(&paths, RESET_WATERMARK_KEY), Some(Value::from(true)));
        assert_eq!(
            stored(&paths, ACCOUNTS_KEY),
            Some(Value::from(vec!["a", "b"]))
        );
    }

    #[test]
    fn with_no_remote_push_pull_and_run_say_sync_is_off_and_build_no_transport() {
        for command in ["push", "pull", "run"] {
            // Arrange
            let paths = paths("sync-off");
            let built = Cell::new(0);

            // Act
            let outcome = sync(&paths, &[command], &built);

            // Assert
            assert_eq!(outcome.code, 0, "{command}: {}", outcome.stderr);
            assert_eq!(outcome.stdout.lines().count(), 1, "{command}");
            assert!(outcome.stdout.contains("sync is off"), "{command}");
            assert_eq!(built.get(), 0, "{command}");
        }
    }

    #[test]
    fn disable_turns_sync_off_and_keeps_the_remote_in_config_json() {
        // Arrange
        let paths = paths("sync-enable-disable");
        let built = Cell::new(0);

        // Act
        let enabled = sync(
            &paths,
            &["enable", "--remote", REMOTE, "--account", "a", "--yes"],
            &built,
        );
        let remote_when_on = stored(&paths, "sync.remote");
        let disabled = sync(&paths, &["disable"], &built);

        // Assert
        assert_eq!(enabled.code, 0, "{}", enabled.stderr);
        assert_eq!(remote_when_on, Some(serde_json::Value::from(REMOTE)));
        assert_eq!(disabled.code, 0, "{}", disabled.stderr);
        assert_eq!(
            stored(&paths, "sync.remote"),
            Some(serde_json::Value::from(REMOTE))
        );
        assert_eq!(
            stored(&paths, "sync.enabled"),
            Some(serde_json::Value::from(false))
        );
        assert_eq!(
            stored(&paths, "sync.accounts"),
            Some(serde_json::json!(["a"]))
        );
        assert_eq!(built.get(), 0);
    }

    #[test]
    fn status_prints_the_remote_host_when_on_and_off_when_not() {
        // Arrange
        let paths = paths("sync-status");
        let built = Cell::new(0);
        let off = sync(&paths, &["status"], &built);
        sync(&paths, &["enable", "--remote", REMOTE, "--yes"], &built);

        // Act
        let on = sync(&paths, &["status"], &built);

        // Assert
        assert!(off.stdout.contains("sync: off"), "{}", off.stdout);
        assert!(on.stdout.contains("sync: on"), "{}", on.stdout);
        assert!(on.stdout.contains("db.example.com"), "{}", on.stdout);
        assert_eq!(built.get(), 0);
    }

    #[test]
    fn a_config_file_that_cannot_be_read_is_never_overwritten_by_enable() {
        // Arrange
        let paths = paths("sync-corrupt");
        let file = crate::config::root(&paths.home).join("config.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"{ not json").unwrap();
        let built = Cell::new(0);

        // Act
        let outcome = sync(&paths, &["enable", "--remote", REMOTE, "--yes"], &built);

        // Assert
        assert_eq!(outcome.code, 1);
        assert!(outcome.stderr.contains("config.json"), "{}", outcome.stderr);
        assert_eq!(std::fs::read(&file).unwrap(), b"{ not json");
    }

    /// The sync crate cannot see aetop's database code, so these tests keep
    /// what it assumes about the database true.
    mod database_contract {
        use super::*;
        use aetop_sync::local_schema::{self, MAX_USAGE_DB_SCHEMA_VERSION};
        use aetop_sync::session::USAGE_DB_FILE;

        const SYNC_TABLES: [&str; 7] = [
            "usage_events",
            "usage_events_remote",
            "account_aliases",
            "sync_state",
            "sync_watermarks",
            "sync_cursors",
            "machine",
        ];

        fn open(tag: &str) -> (Paths, crate::util::store::Connection) {
            let paths = paths(tag);
            let conn = crate::db::open_db(&paths.db).unwrap();
            (paths, conn)
        }

        fn names(conn: &crate::util::store::Connection, sql: &str) -> Vec<String> {
            let mut statement = conn.prepare(sql).unwrap();
            let rows = statement.query_map([], |row| row.get(0)).unwrap();
            rows.map(Result::unwrap).collect()
        }

        #[test]
        fn sync_understands_the_layout_aetop_writes() {
            // Arrange
            let (_, conn) = open("sync-layout");

            // Act
            let checked = local_schema::check(&conn);

            // Assert
            assert_eq!(MAX_USAGE_DB_SCHEMA_VERSION, crate::db::SCHEMA_VERSION);
            assert_eq!(checked, Ok(()));
        }

        #[test]
        fn every_table_sync_touches_exists() {
            // Arrange
            let (_, conn) = open("sync-tables");

            // Act
            let tables = names(&conn, "SELECT name FROM sqlite_master WHERE type = 'table'");

            // Assert
            for table in SYNC_TABLES {
                assert!(tables.iter().any(|t| t == table), "{table}");
            }
        }

        #[test]
        fn every_column_sync_sends_exists_in_usage_events() {
            // Arrange
            let (_, conn) = open("sync-columns");
            let columns = names(&conn, "SELECT name FROM pragma_table_info('usage_events')");

            // Act
            let sent = aetop_sync::tables::usage_events().columns;

            // Assert
            for column in sent {
                assert!(columns.iter().any(|c| c == column.name), "{}", column.name);
            }
        }

        #[test]
        fn sync_opens_the_usage_db_aetop_writes() {
            // Arrange
            let paths = paths("sync-file");

            // Act
            let name = paths.db.file_name().and_then(|n| n.to_str());

            // Assert
            assert_eq!(name, Some(USAGE_DB_FILE));
        }
    }
}
