// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The id and display name of this machine, kept in the one-row `machine`
//! table of `usage.db`. The id is random, so it never derives from a path or
//! hostname.

use crate::run::Paths;
use crate::util::store::{params, Connection, OptionalExtension};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

/// The table holds at most one row, enforced by the `id = 1` check.
pub const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS machine (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    machine_id TEXT NOT NULL,
    name TEXT
);";

/// The random bytes in a version 4 UUID.
pub type IdBytes = [u8; 16];

const VERSION_BYTE: usize = 6;
const VERSION_MASK: u8 = 0x0f;
const VERSION_4: u8 = 0x40;
const VARIANT_BYTE: usize = 8;
const VARIANT_MASK: u8 = 0x3f;
const VARIANT_RFC_4122: u8 = 0x80;
/// The hex digits in each dash-separated group of the id text.
const GROUP_LENGTHS: [usize; 5] = [8, 4, 4, 4, 12];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub id: String,
    /// The name set with `--name`; `None` means the hostname is shown.
    pub name: Option<String>,
}

impl Machine {
    /// The name set with `--name`, else `hostname`.
    pub fn name_or<'a>(&'a self, hostname: &'a str) -> &'a str {
        self.name.as_deref().unwrap_or(hostname)
    }

    pub fn text(&self, hostname: &str) -> String {
        format!("id: {}\nname: {}", self.id, self.name_or(hostname))
    }
}

/// Reads this machine's row, making it on the first call with an id from
/// `generate`.
pub fn load_or_create(
    conn: &Connection,
    generate: impl FnOnce() -> IdBytes,
) -> Result<Machine, String> {
    if let Some(machine) = stored(conn)? {
        return Ok(machine);
    }
    let machine = Machine {
        id: id_text(generate()),
        name: None,
    };
    // OR IGNORE: a concurrent opener may have won; the re-read returns its row.
    conn.execute(
        "INSERT OR IGNORE INTO machine (id, machine_id, name) VALUES (1, ?1, ?2)",
        params![machine.id, machine.name],
    )
    .map_err(|e| format!("failed to store the machine id: {e}"))?;
    stored(conn)?.ok_or_else(|| "the machine row is missing after it was stored".to_string())
}

/// The row of this machine, `None` before it is made.
pub fn stored(conn: &Connection) -> Result<Option<Machine>, String> {
    conn.query_row(
        "SELECT machine_id, name FROM machine WHERE id = 1",
        [],
        |r| {
            Ok(Machine {
                id: r.get(0)?,
                name: r.get(1)?,
            })
        },
    )
    .optional()
    .map_err(|e| format!("failed to read the machine row: {e}"))
}

/// Keeps `name` as the display name. An empty name restores the hostname.
pub fn rename(
    conn: &Connection,
    name: &str,
    generate: impl FnOnce() -> IdBytes,
) -> Result<Machine, String> {
    let mut machine = load_or_create(conn, generate)?;
    machine.name = Some(name.trim().to_string()).filter(|n| !n.is_empty());
    conn.execute(
        "UPDATE machine SET name = ?1 WHERE id = 1",
        params![machine.name],
    )
    .map_err(|e| format!("failed to store the machine name: {e}"))?;
    Ok(machine)
}

/// The hostname of this computer.
pub fn current_hostname() -> String {
    #[cfg(unix)]
    {
        rustix::system::uname()
            .nodename()
            .to_string_lossy()
            .into_owned()
    }
    #[cfg(not(unix))]
    {
        std::env::var("COMPUTERNAME").unwrap_or_default()
    }
}

/// The text of `aetop machine`.
pub fn run(paths: &Paths, name: Option<&str>) -> Result<String, String> {
    let conn = crate::db::open_db(&paths.db)?;
    let machine = match name {
        Some(name) => rename(&conn, name, random_bytes)?,
        None => load_or_create(&conn, random_bytes)?,
    };
    Ok(machine.text(&current_hostname()))
}

/// 16 random bytes. std seeds every `RandomState` with keys from the operating
/// system's random source, so each one yields 8 unpredictable bytes. This
/// avoids a platform-specific random API, since rustix has none on macOS.
pub fn random_bytes() -> IdBytes {
    let mut bytes = [0u8; 16];
    for chunk in bytes.chunks_mut(8) {
        let word = RandomState::new().build_hasher().finish();
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    bytes
}

/// The version 4 UUID text for `bytes`, with the version and variant bits set.
fn id_text(mut bytes: IdBytes) -> String {
    bytes[VERSION_BYTE] = (bytes[VERSION_BYTE] & VERSION_MASK) | VERSION_4;
    bytes[VARIANT_BYTE] = (bytes[VARIANT_BYTE] & VARIANT_MASK) | VARIANT_RFC_4122;
    let mut hex = bytes.iter().map(|b| format!("{b:02x}"));
    let groups: Vec<String> = GROUP_LENGTHS
        .iter()
        .map(|digits| hex.by_ref().take(digits / 2).collect())
        .collect();
    groups.join("-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn is_id_text(text: &str) -> bool {
        let groups: Vec<&str> = text.split('-').collect();
        groups.len() == GROUP_LENGTHS.len()
            && groups.iter().zip(GROUP_LENGTHS).all(|(group, digits)| {
                group.len() == digits && group.bytes().all(|b| b.is_ascii_hexdigit())
            })
    }

    const FIXED: IdBytes = 0x1234_5678_9abc_4def_8123_4567_89ab_cdef_u128.to_be_bytes();
    const FIXED_TEXT: &str = "12345678-9abc-4def-8123-456789abcdef";
    fn dir(tag: &str) -> PathBuf {
        crate::util::scratch_dir(tag)
    }

    fn table() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_SQL).unwrap();
        conn
    }

    fn never() -> IdBytes {
        panic!("the id exists, so no new one is made")
    }

    #[test]
    fn two_reads_give_the_same_id() {
        // Arrange
        let conn = table();
        // Act
        let first = load_or_create(&conn, || FIXED).unwrap();
        let second = load_or_create(&conn, never).unwrap();
        // Assert
        assert_eq!(first, second);
    }

    #[test]
    fn an_empty_table_make_an_id_with_no_name() {
        // Arrange
        let conn = table();
        // Act
        let machine = load_or_create(&conn, || FIXED).unwrap();
        // Assert
        assert_eq!(machine.id, FIXED_TEXT);
        assert_eq!(machine.name, None);
        assert_eq!(
            machine.text("host-a"),
            format!("id: {FIXED_TEXT}\nname: host-a")
        );
    }

    #[test]
    fn the_real_generator_makes_a_random_v4_id() {
        // Arrange
        let conn = table();
        // Act
        let machine = load_or_create(&conn, random_bytes).unwrap();
        // Assert
        assert!(is_id_text(&machine.id), "{}", machine.id);
        assert_eq!(machine.id.as_bytes()[14], b'4');
    }

    #[test]
    fn the_text_sets_the_version_and_variant_bits_and_the_shape() {
        // Arrange
        let all_ones = [0xff; 16];
        let all_zeros = [0x00; 16];
        // Act
        let ones = id_text(all_ones);
        let zeros = id_text(all_zeros);
        // Assert
        assert_eq!(ones, "ffffffff-ffff-4fff-bfff-ffffffffffff");
        assert_eq!(zeros, "00000000-0000-4000-8000-000000000000");
        assert_eq!(id_text(FIXED), FIXED_TEXT);
    }

    #[test]
    fn a_new_name_persists_in_the_table_and_the_id_stays() {
        // Arrange
        let conn = table();
        let before = load_or_create(&conn, || FIXED).unwrap();
        // Act
        rename(&conn, " laptop ", never).unwrap();
        let after = load_or_create(&conn, never).unwrap();
        // Assert
        assert_eq!(after.name.as_deref(), Some("laptop"));
        assert_eq!(after.id, before.id);
    }

    #[test]
    fn an_empty_name_clears_the_name() {
        // Arrange
        let conn = table();
        rename(&conn, "laptop", || FIXED).unwrap();
        // Act
        let machine = rename(&conn, "", never).unwrap();
        // Assert
        assert_eq!(machine.name, None);
        assert_eq!(stored(&conn).unwrap().unwrap().name, None);
    }

    #[test]
    fn each_store_gets_its_own_id() {
        // Arrange
        let (a, b) = (table(), table());
        // Act
        let first = load_or_create(&a, random_bytes).unwrap();
        let second = load_or_create(&b, random_bytes).unwrap();
        let moved = load_or_create(&a, never).unwrap();
        // Assert
        assert_ne!(first.id, second.id);
        assert_eq!(moved.id, first.id);
    }

    #[test]
    fn the_command_prints_the_id_and_applies_a_name() {
        // Arrange
        let mut paths = Paths::from_home(&dir("machine-cmd"));
        paths.db = dir("machine-cmd-data").join("usage.db");
        // Act
        let shown = run(&paths, None).unwrap();
        let renamed = run(&paths, Some("laptop")).unwrap();
        let again = run(&paths, None).unwrap();
        // Assert
        let id_line = shown.lines().next().unwrap();
        assert!(renamed.starts_with(id_line), "{renamed}");
        assert!(renamed.ends_with("name: laptop"), "{renamed}");
        assert_eq!(again, renamed);
    }
}
