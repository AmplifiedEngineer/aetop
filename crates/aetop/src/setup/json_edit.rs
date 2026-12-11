// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! JSON settings edits that keep key order and write the layout Claude Code
//! writes: two-space indent and a trailing newline.

use serde_json::{Map, Value};

use super::Document;

pub(crate) struct JsonDoc {
    root: Value,
}

impl JsonDoc {
    /// A blank file reads as an empty object, so a harness that has not
    /// written its settings yet can still be set up.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        if text.trim().is_empty() {
            return Ok(Self {
                root: Value::Object(Map::new()),
            });
        }
        let root: Value = serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
        if !root.is_object() {
            return Err("not valid settings: the top level is not an object".to_string());
        }
        Ok(Self { root })
    }

    /// Whether the array at `path` holds a hook group that runs `command`.
    pub(crate) fn has_command(&self, path: &[String], command: &str) -> bool {
        lookup(&self.root, path)
            .and_then(Value::as_array)
            .is_some_and(|groups| groups.iter().any(|g| runs(g, command)))
    }

    /// Adds `element` to the array at `path`, creating the array when absent.
    pub(crate) fn append_element(
        &mut self,
        path: &[String],
        element: &Value,
    ) -> Result<(), String> {
        let (key, parents) = split_path(path)?;
        let slot = object_at(&mut self.root, parents)?
            .entry(key.clone())
            .or_insert_with(|| Value::Array(Vec::new()));
        slot.as_array_mut()
            .ok_or_else(|| format!("`{key}` is not an array"))?
            .push(element.clone());
        Ok(())
    }

    /// Takes `command` out of the array at `path`, wherever it now sits. A
    /// group that runs only that command goes whole; in a group the user
    /// added hooks to, only the command's own hook goes. True when something
    /// was removed.
    pub(crate) fn remove_command(&mut self, path: &[String], command: &str) -> bool {
        let Some(root) = self.root.as_object_mut() else {
            return false;
        };
        prune_edit(root, path, &mut |parent, key| {
            parent
                .get_mut(key)
                .and_then(Value::as_array_mut)
                .is_some_and(|groups| drop_command(groups, command))
        })
    }
}

impl Document for JsonDoc {
    fn is_blank(&self) -> bool {
        self.root.as_object().is_some_and(Map::is_empty)
    }

    fn get(&self, path: &[String]) -> Result<Option<Value>, String> {
        Ok(lookup(&self.root, path).cloned())
    }

    fn set(&mut self, path: &[String], value: &Value) -> Result<(), String> {
        let (key, parents) = split_path(path)?;
        object_at(&mut self.root, parents)?.insert(key.clone(), value.clone());
        Ok(())
    }

    fn remove(&mut self, path: &[String]) {
        if let Some(root) = self.root.as_object_mut() {
            prune_edit(root, path, &mut |parent, key| {
                parent.shift_remove(key).is_some()
            });
        }
    }

    fn render(&self) -> String {
        // Serializing a `Value` cannot fail: every key is a string.
        let mut text = serde_json::to_string_pretty(&self.root).unwrap_or_default();
        text.push('\n');
        text
    }
}

fn split_path(path: &[String]) -> Result<(&String, &[String]), String> {
    path.split_last()
        .ok_or_else(|| "the key path is empty".to_string())
}

fn lookup<'a>(root: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter()
        .try_fold(root, |node, key| node.get(key.as_str()))
}

/// The object at `path` below `node`, creating each missing level.
fn object_at<'a>(
    node: &'a mut Value,
    path: &[String],
) -> Result<&'a mut Map<String, Value>, String> {
    let mut node = node;
    let mut parent = "the top level";
    for key in path {
        let map = node
            .as_object_mut()
            .ok_or_else(|| format!("`{key}` cannot be added: {parent} is not an object"))?;
        node = map
            .entry(key.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        parent = key;
    }
    node.as_object_mut()
        .ok_or_else(|| format!("`{parent}` is not an object"))
}

/// Applies `edit` to the entry at `path`, then drops each container the edit
/// left empty on the way back up, so an undone change leaves no stub behind.
fn prune_edit(
    map: &mut Map<String, Value>,
    path: &[String],
    edit: &mut dyn FnMut(&mut Map<String, Value>, &str) -> bool,
) -> bool {
    let Some((key, rest)) = path.split_first() else {
        return false;
    };
    let changed = if rest.is_empty() {
        edit(map, key)
    } else {
        map.get_mut(key)
            .and_then(Value::as_object_mut)
            .is_some_and(|child| prune_edit(child, rest, edit))
    };
    if changed && map.get(key).is_some_and(is_empty_container) {
        map.shift_remove(key);
    }
    changed
}

fn is_empty_container(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.is_empty(),
        Value::Array(items) => items.is_empty(),
        _ => false,
    }
}

fn hooks_of(group: &Value) -> &[Value] {
    group
        .get("hooks")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn command_of(hook: &Value) -> Option<&str> {
    hook.get("command").and_then(Value::as_str)
}

fn runs(group: &Value, command: &str) -> bool {
    hooks_of(group)
        .iter()
        .any(|h| command_of(h) == Some(command))
}

fn drop_command(groups: &mut Vec<Value>, command: &str) -> bool {
    let before = groups.len();
    let mut changed = false;
    groups.retain_mut(|group| {
        if !runs(group, command) {
            return true;
        }
        changed = true;
        let Some(hooks) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
            return true;
        };
        hooks.retain(|h| command_of(h) != Some(command));
        !hooks.is_empty()
    });
    changed || groups.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CLAUDE: &str = include_str!("../../tests/fixtures/setup/claude-settings.json");

    fn path(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|k| (*k).to_string()).collect()
    }

    fn parsed(text: &str) -> JsonDoc {
        JsonDoc::parse(text).expect("fixture parses")
    }

    fn group(command: &str) -> Value {
        json!({"matcher": "", "hooks": [{"type": "command", "command": command}]})
    }

    #[test]
    fn a_set_then_remove_returns_claude_codes_bytes() {
        // Arrange
        let mut doc = parsed(CLAUDE);

        // Act
        doc.set(&path(&["env", "OTEL_LOG_TOOL_DETAILS"]), &json!("1"))
            .expect("set");
        let edited = doc.render();
        doc.remove(&path(&["env", "OTEL_LOG_TOOL_DETAILS"]));

        // Assert
        assert!(edited.contains("\"OTEL_LOG_TOOL_DETAILS\": \"1\""));
        assert_eq!(doc.render(), CLAUDE);
    }

    #[test]
    fn a_key_under_a_missing_parent_is_created_and_the_parent_goes_with_it() {
        // Arrange
        let mut doc = parsed(CLAUDE);

        // Act
        doc.set(&path(&["statusLine", "command"]), &json!("aetop status"))
            .expect("set");
        let created = doc.get(&path(&["statusLine", "command"])).expect("get");
        doc.remove(&path(&["statusLine", "command"]));

        // Assert
        assert_eq!(created, Some(json!("aetop status")));
        assert_eq!(doc.render(), CLAUDE);
    }

    #[test]
    fn replacing_a_key_keeps_its_place_in_the_object() {
        // Arrange
        let mut doc = parsed(CLAUDE);

        // Act
        doc.set(&path(&["env", "FOO"]), &json!("baz")).expect("set");

        // Assert
        let env = doc.get(&path(&["env"])).expect("get").expect("env");
        let keys: Vec<_> = env.as_object().expect("object").keys().collect();
        assert_eq!(keys, ["FOO", "OTEL_EXPORTER_OTLP_ENDPOINT"]);
    }

    #[test]
    fn removing_a_key_in_the_middle_keeps_the_order_of_the_rest() {
        // Arrange
        let mut doc = parsed(r#"{"a": 1, "b": 2, "c": 3, "d": 4}"#);

        // Act
        doc.remove(&path(&["b"]));

        // Assert
        let keys: Vec<_> = doc.root.as_object().expect("object").keys().collect();
        assert_eq!(keys, ["a", "c", "d"]);
    }

    #[test]
    fn an_empty_container_the_user_had_stays_when_nothing_was_removed() {
        // Arrange
        let mut doc = parsed(CLAUDE);

        // Act
        doc.remove(&path(&["permissions", "deny", "missing"]));

        // Assert
        assert_eq!(doc.render(), CLAUDE);
    }

    #[test]
    fn text_that_is_not_a_json_object_does_not_parse() {
        for text in ["{", "[1, 2]", "{\"a\": 1,}", "// note\n{}"] {
            // Act
            let result = JsonDoc::parse(text);

            // Assert
            assert!(result.is_err(), "{text:?} should not parse");
        }
    }

    #[test]
    fn an_empty_file_reads_as_an_empty_object() {
        // Act
        let doc = JsonDoc::parse("  \n").expect("parse");

        // Assert
        assert_eq!(doc.render(), "{}\n");
    }

    #[test]
    fn setting_a_key_below_a_value_that_is_not_an_object_is_refused() {
        // Arrange
        let mut doc = parsed(CLAUDE);

        // Act
        let result = doc.set(&path(&["model", "name"]), &json!("x"));

        // Assert
        assert!(result.expect_err("refused").contains("model"));
        assert_eq!(doc.render(), CLAUDE);
    }

    #[test]
    fn an_added_hook_group_is_found_and_removing_it_returns_the_bytes() {
        // Arrange
        let mut doc = parsed(CLAUDE);
        let at = path(&["hooks", "SessionStart"]);

        // Act
        doc.append_element(&at, &group("aetop hook start"))
            .expect("append");
        let found = doc.has_command(&at, "aetop hook start");
        let removed = doc.remove_command(&at, "aetop hook start");

        // Assert
        assert!(found);
        assert!(removed);
        assert_eq!(doc.render(), CLAUDE);
    }

    #[test]
    fn removing_a_command_leaves_the_users_groups_in_order() {
        // Arrange
        let mut doc = parsed(CLAUDE);
        let at = path(&["hooks", "Stop"]);
        doc.append_element(&at, &group("aetop hook stop"))
            .expect("append");
        doc.append_element(&at, &group("after")).expect("append");

        // Act
        doc.remove_command(&at, "aetop hook stop");

        // Assert
        let commands: Vec<_> = doc
            .get(&at)
            .expect("get")
            .expect("array")
            .as_array()
            .expect("array")
            .iter()
            .map(|g| {
                g["hooks"][0]["command"]
                    .as_str()
                    .expect("command")
                    .to_string()
            })
            .collect();
        assert_eq!(commands, ["notify-send done", "after"]);
    }

    #[test]
    fn a_group_the_user_added_our_command_to_keeps_the_users_hooks() {
        // Arrange
        let mut doc = parsed(
            r#"{"hooks": {"Stop": [{"hooks": [
                {"type": "command", "command": "mine"},
                {"type": "command", "command": "aetop hook stop"}]}]}}"#,
        );
        let at = path(&["hooks", "Stop"]);

        // Act
        let removed = doc.remove_command(&at, "aetop hook stop");

        // Assert
        assert!(removed);
        assert!(!doc.has_command(&at, "aetop hook stop"));
        assert!(doc.has_command(&at, "mine"));
    }

    #[test]
    fn a_command_that_is_not_there_removes_nothing() {
        // Arrange
        let mut doc = parsed(CLAUDE);

        // Act
        let removed = doc.remove_command(&path(&["hooks", "Stop"]), "aetop hook stop");

        // Assert
        assert!(!removed);
        assert_eq!(doc.render(), CLAUDE);
    }
}
