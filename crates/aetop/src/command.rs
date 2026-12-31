// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The `usage` subcommands, as a clap enum the host program embeds.

use clap::Subcommand;

/// `aetop` subcommands.
#[derive(Subcommand, Debug, Clone)]
pub enum UsageCommand {
    /// Run the local OpenTelemetry receiver in the foreground
    ///
    /// Listens on 127.0.0.1 only (default port 47328, chosen once and then kept; the
    /// next free port is chosen on the first run when that one is taken; an existing
    /// install keeps the port it recorded) and stores API request cost and token
    /// rows,
    /// tool call timings and API errors from Claude Code's JSON telemetry.
    /// Prompts, tool content, paths, emails and user ids are never stored. A
    /// second start reports the running collector (`aetop status`
    /// shows it too). It stops by itself after the idle time, counted from the
    /// last heartbeat or telemetry request, so a status check does not keep it alive.
    /// Use `--idle-seconds 0` to keep it running in a tmux window. Sessions that sent no
    /// telemetry are read from transcripts as before. When the settings that `setup` wrote point at it and
    /// none runs, the session hooks start one that stops after the idle time.
    ///
    /// Example: `aetop collect --idle-seconds 3600`
    Collect {
        /// Port to listen on. It is an error when the port is busy. Defaults to the recorded port, chosen once (47328, or the next free one when that is taken) and kept. A port given here also replaces the recorded one; run `aetop setup` afterwards.
        #[arg(long)]
        port: Option<u16>,
        /// Stop after this many seconds with no request; 0 means never. Defaults to the `collector.idleMinutes` setting (30 minutes)
        #[arg(long)]
        idle_seconds: Option<u64>,
        /// When another collector holds the lock, wait for it to stop and then take over, instead of exiting. The login service uses this
        #[arg(long)]
        wait: bool,
        /// Start a detached collector with the other options and return. The
        /// Windows login service uses this, so no console window stays open
        #[arg(long, hide = true)]
        detach: bool,
    },
    /// Show whether the telemetry receiver is running
    ///
    /// Prints how telemetry is configured (on with the collector running, off because you
    /// disabled it in your Claude Code settings, or off because nothing sets it) with a one-line
    /// fix, then the pid, port, idle limit, how many telemetry rows are stored
    /// (API requests, tool calls, API errors, metric points), the retention limits, and the time of the newest
    /// event. It never prints the token. With `--json` it
    /// prints the same as JSON. Exit code 0 whether or not a receiver runs.
    ///
    /// Example: `aetop status --json`
    Status {
        /// Print the status as JSON
        #[arg(long)]
        json: bool,
    },
    /// Stop the running telemetry collector
    ///
    /// Asks the collector that holds the lock to stop through its
    /// authenticated shutdown route and waits up to 3 seconds for it to let
    /// go. One that does not answer is killed, but only after checking that
    /// the process is really the aetop collector. Prints `stopped`, or
    /// `not running` with exit code 0 when no collector runs. The next
    /// session starts a new one. A collector from
    /// 0.38.0 or older holds no lock, so this does not see it.
    ///
    /// Example: `aetop stop`
    Stop,
    /// Show where aetop can read your usage limits on this machine
    ///
    /// Lists which sources exist: the plan fields and cached usage numbers
    /// in the Claude Code config file (`~/.claude.json`), the stored
    /// readings and the manual `usage.budget.*` keys. It prints field names,
    /// ages, the plan label, the window percentages and the manual budget
    /// amounts, and never an email, name, id, organization or token. Run it
    /// on a machine where the limits look wrong and share the output. Add
    /// `--raw` to also print the values of six plan fields (billing type,
    /// organization type, seat tier, the two rate limit tiers and the extra
    /// usage flag) and the numbers behind each choice: the cache fetch time as
    /// written and the type of each cache field. It only reads files and
    /// creates nothing.
    ///
    /// Example: `aetop doctor --raw`
    Doctor {
        /// Also print the plan field values and the cached spend limit
        #[arg(long)]
        raw: bool,
    },
    /// Delete old telemetry rows
    ///
    /// Removes telemetry rows older than 90 days and the oldest rows beyond
    /// 500000 per table. The receiver does the same when it starts and every
    /// few hours. Transcript data and every total are left
    /// alone, because totals come from transcripts.
    ///
    /// Example: `aetop prune --dry-run`
    Prune {
        /// Say what would be removed without deleting anything
        #[arg(long)]
        dry_run: bool,
    },
    /// List the accounts in the usage store, name them and move events
    ///
    /// Every usage event carries an account key: the email Claude Code was
    /// signed in to, or a `token:` fingerprint. These commands show the keys,
    /// give each one a display name and relabel events recorded under the wrong account.
    ///
    /// Example: `aetop account list`
    Account {
        /// Usage database file to use instead of the default, such as a backup copy
        #[arg(long, global = true, value_name = "FILE")]
        db: Option<std::path::PathBuf>,
        #[command(subcommand)]
        command: AccountCommand,
    },
    /// Read and change the usage settings
    ///
    /// Example: `aetop config set usage.theme dark`
    Config {
        #[command(subcommand)]
        command: super::config_cmd::ConfigCommand,
    },
    /// Record a coding session event (run by the harness hooks)
    ///
    /// Starts the collector when none runs, tells it the harness is in use and
    /// records the session's state. Reads the harness's hook JSON on stdin, or
    /// Codex's notify JSON from the last argument.
    /// Always exits 0 and prints nothing. `event` is one of start,
    /// prompt, stop, waiting, end or turn.
    ///
    /// Example: `aetop hook stop`
    Hook {
        /// start, prompt, stop, waiting, end or turn
        event: String,
        /// Codex passes its notify JSON here, as the last argument. After
        /// `--then` comes another program to start with the same JSON
        #[arg(num_args = 0.., allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Point Claude Code and Codex at AE Agent Budget Dashboard
    ///
    /// Writes the telemetry settings into Claude Code's `~/.claude/settings.json` and
    /// Codex's `~/.codex/config.toml`, with the session hooks for Claude Code and the
    /// `notify` program for Codex. Every change is recorded so `aetop uninstall`
    /// can put it back. Without `--harness` it asks which harness to set up.
    /// When a harness already sends its telemetry elsewhere, it asks whether to
    /// overwrite that, and the default is yes. With no telemetry set it adds its own
    /// without asking. `--keep-telemetry` leaves what is there. When Codex already runs
    /// another program at the end of a turn, it asks to keep that program and start it
    /// from the aetop hook, and the default is yes.
    /// `--yes` takes these defaults.
    ///
    /// Setup also offers a background service that keeps collecting while aetop is
    /// closed (a launchd agent on macOS, a systemd user unit on Linux), so the
    /// dashboard opens with current data. It is on by default, `--daemon` and
    /// `--no-daemon` answer it, and `aetop uninstall` removes it. Without a terminal
    /// and without `--yes`, it is off unless you pass `--daemon`. A machine with no
    /// user service manager skips it and setup still succeeds. `--dry-run` prints
    /// what would change and changes nothing.
    ///
    /// Example: `aetop setup --harness claude --daemon --yes`
    Setup {
        /// Set up one harness (claude, codex or all). Without it, asks
        #[arg(long, value_enum)]
        harness: Option<crate::setup::cmd::HarnessChoice>,
        /// Do not ask; take the default answer to every question
        #[arg(long)]
        yes: bool,
        /// Install the background service without asking
        #[arg(long, conflicts_with = "no_daemon")]
        daemon: bool,
        /// Do not install the background service
        #[arg(long)]
        no_daemon: bool,
        /// Leave telemetry that already goes somewhere else as it is
        #[arg(long)]
        keep_telemetry: bool,
        /// Print what setup would change and change nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// Undo what `aetop setup` changed
    ///
    /// Puts back every setting setup changed, in Claude Code's and Codex's
    /// files, removes the files setup created, prints each change it cannot
    /// undo and deletes the manifest. With no manifest it prints one line and
    /// changes nothing. Backups of the edited files stay in aetop's folder.
    ///
    /// Example: `aetop uninstall`
    Uninstall,
    /// Sync usage between your machines through a remote database (off until you turn it on)
    ///
    /// Nothing is sent, and nothing talks to the network, until `enable` sets a
    /// remote. Then `push` sends the new usage rows of the accounts you named,
    /// `pull` copies the rows the other machines sent, and `run` does both.
    /// Account and repo leave as salted hashes, and a machine name only when
    /// you set one with `enable --name`; session ids, branches, paths
    /// and emails never leave. The database token comes from an environment
    /// variable, which `enable` saves to an owner-only file for the background
    /// service. `disable` deletes that file, turns sync off again and keeps
    /// the local data, and `purge` also removes this machine's rows from the
    /// remote. Add `--help` after a command for its options.
    ///
    /// Example: `aetop sync enable --remote libsql://my-db.turso.io --account you@example.com`
    #[command(disable_help_flag = true)]
    Sync {
        /// enable, disable, status, test, push, pull, run or purge, then its options
        #[arg(num_args = 0.., allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Show this machine's id and name, or rename it
    ///
    /// The id is a random UUID made once and kept in the data folder, so it
    /// survives a changed hostname or home folder. The name defaults to the
    /// hostname. Both stay on this machine.
    ///
    /// Example: `aetop machine --name laptop`
    Machine {
        /// Display name to keep for this machine; an empty name restores the hostname
        #[arg(long)]
        name: Option<String>,
    },
}

/// `aetop account` subcommands.
#[derive(Subcommand, Debug, Clone)]
pub enum AccountCommand {
    /// List the accounts with their events, cost and time span
    List,
    /// Print the account key for CLAUDE_CODE_OAUTH_TOKEN in this shell
    ///
    /// A session started with that variable set is recorded under a key like
    /// `token:ab12cd34`, made from the token with a one way hash. This prints
    /// the key and never the token. Run it in a shell that has the variable
    /// set, then use the key with `account name` and `account assign`.
    ///
    /// Example: `aetop account fingerprint`
    Fingerprint,
    /// Give an account key a display name, or clear it with an empty name
    ///
    /// Example: `aetop account name you@example.com Company`
    Name {
        /// Account key shown by `account list`
        key: String,
        /// Display name to show; empty clears it
        name: String,
    },
    /// List the sessions that start in a window
    ///
    /// Shows each session id with its first and last event time, repo, event
    /// count, cost and account label, oldest first. Use an id as the boundary
    /// of `account assign`. Times are on your local clock; add `--utc` for
    /// UTC. The window is the last 7 days unless `--from` and `--to` say
    /// otherwise.
    ///
    /// Example: `aetop account sessions --from 2026-10-30 --to 2026-11-04`
    Sessions {
        /// Start of the window, like 2026-10-30 or 2026-10-30T08:00
        #[arg(long)]
        from: Option<String>,
        /// End of the window (not included)
        #[arg(long)]
        to: Option<String>,
    },
    /// Compare cost on each side of session boundaries with a dashboard
    ///
    /// Give the daily totals you read from the Claude web dashboard of the
    /// account that owns the later sessions, as `YYYY-MM-DD=amount`. For each
    /// session that starts in the window, taken as the boundary, it prints
    /// the local cost per listed day before it and from it on, and how far
    /// the later side is from the dashboard. The closest boundaries print
    /// first. Days are on your local clock; add `--utc` for UTC.
    ///
    /// Example: `aetop account reconcile --from 2026-10-30 --to 2026-11-04 --dashboard 2026-11-03=285.03`
    Reconcile {
        /// Start of the window, like 2026-10-30
        #[arg(long)]
        from: String,
        /// End of the window (not included)
        #[arg(long)]
        to: String,
        /// Dashboard daily total, like 2026-11-03=285.03; repeat for more days
        #[arg(long, required = true, value_name = "DAY=AMOUNT")]
        dashboard: Vec<String>,
        /// Print this many results, closest boundary first; 0 prints all
        #[arg(long, default_value_t = 5)]
        top: usize,
    },
    /// Move events to another account, by time range or by session
    ///
    /// Prints how many events and how much cost would move and changes
    /// no events until you add `--confirm`. Times are read on your local clock;
    /// add `--utc` for UTC. By time, give `--from` and `--to` (the end is not
    /// included) and each event moves by its own time. By session, give
    /// `--before-session` or `--through-session` with `--from` or
    /// `--from-session` as the start, and every event of each session that
    /// starts in that span moves. An applied move is numbered and `account
    /// undo` reverses it. Running the same move again moves nothing.
    ///
    /// To change one session only, add `--session`: it limits the move to the
    /// events of that session. With `--from` or `--to` it moves that part of
    /// the session; without them it moves the whole session.
    ///
    /// Example: `aetop account assign --from 2026-11-01T00:00 --to 2026-11-02T12:00 --as personal`
    Assign {
        /// First instant to move, like 2026-11-01T00:00 (a bare date means midnight)
        #[arg(long)]
        from: Option<String>,
        /// First instant not to move, like 2026-11-02T12:00
        #[arg(long, conflicts_with_all = ["before_session", "through_session"])]
        to: Option<String>,
        /// Start with the sessions from this one on (its id from `account sessions`)
        #[arg(long, value_name = "SESSION", conflicts_with = "from")]
        from_session: Option<String>,
        /// End before this session starts
        #[arg(long, value_name = "SESSION", conflicts_with = "through_session")]
        before_session: Option<String>,
        /// End with this session included
        #[arg(long, value_name = "SESSION")]
        through_session: Option<String>,
        /// Move only events of this session (its id from `account sessions`)
        #[arg(
            long,
            value_name = "SESSION",
            conflicts_with_all = ["from_session", "before_session", "through_session"]
        )]
        session: Option<String>,
        /// Account key or name that receives the events
        #[arg(long = "as", value_name = "KEY_OR_NAME")]
        target: String,
        /// Move only events now labeled with this account key or name
        #[arg(long, value_name = "KEY_OR_NAME")]
        was: Option<String>,
        /// Apply the move; without it nothing changes
        #[arg(long)]
        confirm: bool,
    },
    /// Reverse the newest applied move, or the one with this number
    Undo {
        /// Move number printed by `account assign`
        id: Option<i64>,
    },
}
