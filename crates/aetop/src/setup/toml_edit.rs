// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! TOML settings edits through the `toml_edit` crate, which keeps comments and
//! layout.

use ::toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value};
use serde_json::{Map, Number, Value as Json};

use super::Document;

pub(crate) struct TomlDoc {
    doc: DocumentMut,
}

impl TomlDoc {
    /// The parser's own message can quote the offending line, which may hold a
    /// token, so only its short description is kept.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let doc = text
            .parse::<DocumentMut>()
            .map_err(|e| format!("not valid TOML: {}", e.message()))?;
        Ok(Self { doc })
    }
}

impl Document for TomlDoc {
    fn is_blank(&self) -> bool {
        self.doc.to_string().trim().is_empty()
    }

    fn get(&self, path: &[String]) -> Result<Option<Json>, String> {
        let item = path.iter().try_fold(self.doc.as_item(), |node, key| {
            node.as_table_like().and_then(|table| table.get(key))
        });
        item.map(item_to_json).transpose()
    }

    fn set(&mut self, path: &[String], value: &Json) -> Result<(), String> {
        let (key, parents) = path
            .split_last()
            .ok_or_else(|| "the key path is empty".to_string())?;
        let mut new = json_to_value(value)?;
        let table = table_at(self.doc.as_table_mut(), parents)?;
        match table.get_mut(key) {
            Some(item) => {
                if let Some(old) = item.as_value() {
                    *new.decor_mut() = old.decor().clone();
                }
                *item = Item::Value(new);
            }
            None => {
                table.insert(key, Item::Value(new));
            }
        }
        Ok(())
    }

    fn remove(&mut self, path: &[String]) {
        remove_pruning(self.doc.as_table_mut(), path);
    }

    fn render(&self) -> String {
        self.doc.to_string()
    }
}

/// The table at `path`, creating each missing level as an implicit table, so
/// it prints no header of its own until it holds a key.
fn table_at<'a>(
    root: &'a mut dyn TableLike,
    path: &[String],
) -> Result<&'a mut dyn TableLike, String> {
    let mut table = root;
    for key in path {
        let mut fresh = Table::new();
        fresh.set_implicit(true);
        table = table
            .entry(key)
            .or_insert(Item::Table(fresh))
            .as_table_like_mut()
            .ok_or_else(|| format!("`{key}` is not a table"))?;
    }
    Ok(table)
}

/// Removes the key at `path`, then each table that this left empty, so an
/// undone change leaves no stub behind.
fn remove_pruning(table: &mut dyn TableLike, path: &[String]) -> bool {
    let Some((key, rest)) = path.split_first() else {
        return false;
    };
    let removed = if rest.is_empty() {
        table.remove(key).is_some()
    } else {
        table
            .get_mut(key)
            .and_then(Item::as_table_like_mut)
            .is_some_and(|child| remove_pruning(child, rest))
    };
    if removed
        && table
            .get(key)
            .and_then(Item::as_table_like)
            .is_some_and(TableLike::is_empty)
    {
        table.remove(key);
    }
    removed
}

fn item_to_json(item: &Item) -> Result<Json, String> {
    match item {
        Item::None => Ok(Json::Null),
        Item::Value(value) => value_to_json(value),
        Item::Table(table) => table_to_json(table),
        Item::ArrayOfTables(tables) => tables
            .iter()
            .map(|table| table_to_json(table))
            .collect::<Result<_, _>>()
            .map(Json::Array),
    }
}

fn table_to_json(table: &dyn TableLike) -> Result<Json, String> {
    table
        .iter()
        .map(|(key, item)| Ok((key.to_string(), item_to_json(item)?)))
        .collect::<Result<Map<_, _>, String>>()
        .map(Json::Object)
}

fn value_to_json(value: &Value) -> Result<Json, String> {
    match value {
        Value::String(s) => Ok(Json::String(s.value().clone())),
        Value::Integer(n) => Ok(Json::from(*n.value())),
        Value::Float(f) => Number::from_f64(*f.value())
            .map(Json::Number)
            .ok_or_else(|| "a TOML float that is not a finite number".to_string()),
        Value::Boolean(b) => Ok(Json::Bool(*b.value())),
        Value::Datetime(_) => Err("a TOML date or time value is not supported".to_string()),
        Value::Array(items) => items
            .iter()
            .map(value_to_json)
            .collect::<Result<_, _>>()
            .map(Json::Array),
        Value::InlineTable(table) => table_to_json(table),
    }
}

fn json_to_value(json: &Json) -> Result<Value, String> {
    match json {
        Json::Null => Err("TOML has no null value".to_string()),
        Json::Bool(b) => Ok(Value::from(*b)),
        Json::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => Ok(Value::from(i)),
            (None, Some(f)) if !n.is_u64() => Ok(Value::from(f)),
            _ => Err("a number too large for TOML".to_string()),
        },
        Json::String(s) => Ok(Value::from(s.as_str())),
        Json::Array(items) => items
            .iter()
            .map(json_to_value)
            .collect::<Result<_, _>>()
            .map(Value::Array),
        Json::Object(map) => {
            let mut table = InlineTable::new();
            for (key, value) in map {
                table.insert(key, json_to_value(value)?);
            }
            Ok(Value::InlineTable(table))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CODEX: &str = include_str!("../../tests/fixtures/setup/codex-config.toml");

    fn path(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|k| (*k).to_string()).collect()
    }

    fn parsed(text: &str) -> TomlDoc {
        TomlDoc::parse(text).expect("fixture parses")
    }

    #[test]
    fn a_new_table_and_key_come_out_again_with_the_comments_untouched() {
        // Arrange
        let mut doc = parsed(CODEX);
        let key = path(&["otel", "environment"]);

        // Act
        doc.set(&key, &json!("aetop")).expect("set");
        let edited = doc.render();
        doc.remove(&key);

        // Assert
        assert!(edited.contains("[otel]\nenvironment = \"aetop\"\n"));
        assert!(edited.starts_with("# Codex config, edited by hand.\n"));
        assert_eq!(doc.render(), CODEX);
    }

    #[test]
    fn a_key_added_to_an_existing_table_leaves_its_comment_and_comes_out_again() {
        // Arrange
        let mut doc = parsed(CODEX);
        let key = path(&["tui", "theme"]);

        // Act
        doc.set(&key, &json!("dark")).expect("set");
        let edited = doc.render();
        doc.remove(&key);

        // Assert
        assert!(edited.contains(
            "# Show a desktop note when a turn ends.\nnotifications = true\ntheme = \"dark\"\n"
        ));
        assert_eq!(doc.render(), CODEX);
    }

    #[test]
    fn replacing_a_value_keeps_the_comment_after_it_and_putting_it_back_returns_the_bytes() {
        // Arrange
        let mut doc = parsed(CODEX);
        let key = path(&["model"]);

        // Act
        doc.set(&key, &json!("gpt-6")).expect("set");
        let edited = doc.render();
        doc.set(&key, &json!("gpt-5")).expect("set");

        // Assert
        assert!(edited.contains("model = \"gpt-6\"  # default model\n"));
        assert_eq!(doc.render(), CODEX);
    }

    #[test]
    fn values_read_back_as_json() {
        // Arrange
        let doc = parsed(
            "n = 3\nf = 1.5\nb = true\ns = \"x\"\na = [1, 2]\nt = { k = \"v\" }\n[table]\ninner = 1\n",
        );

        // Act
        let read = |keys: &[&str]| doc.get(&path(keys)).expect("get");

        // Assert
        assert_eq!(read(&["n"]), Some(json!(3)));
        assert_eq!(read(&["f"]), Some(json!(1.5)));
        assert_eq!(read(&["b"]), Some(json!(true)));
        assert_eq!(read(&["s"]), Some(json!("x")));
        assert_eq!(read(&["a"]), Some(json!([1, 2])));
        assert_eq!(read(&["t"]), Some(json!({"k": "v"})));
        assert_eq!(read(&["table"]), Some(json!({"inner": 1})));
        assert_eq!(read(&["table", "missing"]), None);
        assert_eq!(read(&["s", "below"]), None);
    }

    #[test]
    fn an_inline_table_value_goes_in_and_reads_back_equal() {
        // Arrange
        let mut doc = parsed(CODEX);
        let key = path(&["otel", "exporter"]);
        let value =
            json!({"otlp-http": {"endpoint": "http://127.0.0.1:47328", "protocol": "json"}});

        // Act
        doc.set(&key, &value).expect("set");

        // Assert
        assert_eq!(doc.get(&key).expect("get"), Some(value));
    }

    #[test]
    fn a_value_toml_cannot_hold_is_refused_and_the_file_is_unchanged() {
        // Arrange
        let mut doc = parsed(CODEX);

        // Act
        let result = doc.set(&path(&["otel", "x"]), &json!(null));

        // Assert
        assert!(result.is_err());
        assert_eq!(doc.render(), CODEX);
    }

    #[test]
    fn setting_a_key_below_a_value_that_is_not_a_table_is_refused() {
        // Arrange
        let mut doc = parsed(CODEX);

        // Act
        let result = doc.set(&path(&["model", "name"]), &json!("x"));

        // Assert
        assert!(result.expect_err("refused").contains("model"));
    }

    #[test]
    fn broken_toml_does_not_parse_and_the_message_holds_no_file_text() {
        // Act
        let error = TomlDoc::parse("token = \"secret-value\nother = 1\n")
            .err()
            .expect("does not parse");

        // Assert
        assert!(!error.contains("secret-value"), "{error}");
    }
}
