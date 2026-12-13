# Setup manifest, version 1

`aetop setup` records every change it makes to a harness's own files in a manifest, and `aetop uninstall` reads it to put each change back. Other programs may read the same file, so the encoding below is a contract. A change to it needs a new `version`.

`crates/aetop/tests/fixtures/setup-manifest-v1.json` is the shared example. It holds an entry of every kind. aetop's tests check that a setup on a matching home writes exactly that file.

## Where it lives

`~/.config/ae/aetop/setup.json`, mode 0600, in a folder of mode 0700. The `prior` and `written` values can hold the collector's bearer token, so the file is never world readable. Backups of the edited files sit beside it in `~/.config/ae/aetop/backups/`, with the same modes (see Backups).

## Shape

```json
{
  "version": 1,
  "entries": [ { "kind": "value", "...": "..." } ]
}
```

`version` is the number `1`. A reader that finds any other version treats the manifest as listing nothing. aetop refuses to overwrite a manifest it cannot read.

Entries are in the order setup made them. Restore goes through them from the last to the first.

## Entry fields

Every entry has `kind`, `owner` and `state`. The other fields depend on the kind.

| Field | Meaning |
|---|---|
| `kind` | `value`, `array_element` or `unrestorable`. |
| `file` | The edited file as a path below the home folder with a leading `~/`, for example `~/.claude/settings.json`. Never absolute, never with `..`. |
| `format` | `json` or `toml`. |
| `key_path` | A JSON array of strings, the keys from the top of the file, for example `["env", "OTEL_EXPORTER_OTLP_ENDPOINT"]`. |
| `prior` | What the key held before setup: its JSON value, or the object `{"absent": true}` when the key did not exist. A TOML value is stored as the same JSON value. |
| `written` | What setup put there, as a JSON value. |
| `accepted` | On a `value` entry, the earlier `written` values that a crashed re-run may have left in the file. A JSON array, absent when empty. |
| `command` | The exact command string an `array_element` runs. |
| `description` | The one line an `unrestorable` entry prints on uninstall. |
| `created_file` | `true` on the first entry of a file that did not exist before setup. Absent otherwise. Uninstall deletes such a file once nothing else is left in it. |
| `owner` | `aetop`, the program that made the change. |
| `state` | `pending` or `applied`. |

### `value`

One key's whole value. Fields: `kind`, `file`, `format`, `key_path`, `prior`, `written`, `accepted` (optional), `owner`, `state`.

### `array_element`

One element of the array at `key_path`, found again by the exact `command` string it runs. For Claude Code hooks the element is the matcher group whose `hooks` list holds only that command. Fields: `kind`, `file`, `format`, `key_path`, `command`, `written` (the element), `owner`, `state`. It has no `prior`, because the array did not hold the element before. Only JSON files take array elements.

### `unrestorable`

A change uninstall cannot undo. Fields: `kind`, `description`, `owner`, `state`. It has no `file`, `format` or `key_path`, so a reader that looks entries up by file and key path must skip an entry that lacks them.

## How an edit proceeds

1. Before the first edit of a file, copy it to the backups folder.
2. Write the entry with state `pending`.
3. Edit the file atomically (a temp file and a rename).
4. Write the entry again with state `applied`.

A crash leaves the entry `pending`, and the file either unchanged or already edited. Restore handles both with the same rule.

Setup run again on the same key keeps the entry's `prior`, and only updates `written`. The old `written` moves into `accepted`, because a re-run that crashes may or may not have reached the file. Once the re-run finishes and the entry is `applied`, `accepted` is emptied, because the file then holds `written`. For an `array_element`, setup adds the element only when no element running that `command` exists, so a re-run adds nothing.

## Restore

- `value`: set the key back to `prior` (remove it when `prior` is absent) only while its current value equals `written` or one of the `accepted` values. When it equals `prior` already, nothing is done. Otherwise the key is left alone and one line names it. The line never shows a value.
- `array_element`: remove the element that runs `command`, wherever it now sits in the array. A group that runs only that command goes whole. In a group the user added hooks to, only that command's own hook goes. The user's other elements keep their order.
- `unrestorable`: print `description`, change nothing.

A table or array that restore leaves empty is removed too, so an undone change leaves no stub behind. After the entries are restored, a file whose first entry has `created_file` is deleted when nothing is left in it, and so is its folder when that is empty. A file the user has added to since stays, and one line says so. A file that existed before setup is never deleted.

## File formats

JSON keeps its key order and is written with a two space indent and a trailing newline, the format Claude Code writes. A JSON file in another layout is rewritten in that format, with the same value. TOML is edited in place and keeps comments and layout. A file that does not parse is not touched, and setup stops for that harness with one line.

## Backups

The first edit of a file copies it to `backups/<name>.<epoch>` in the manifest folder, where `<name>` is the file's name and `<epoch>` the time in seconds. The folder has mode 0700 and each copy mode 0600, because a settings `env` block can hold secrets.

## For a reader

To tell whether a key is aetop's, look for any entry whose `file` equals the string `~/.claude/settings.json` and whose `key_path` equals the array `["env", "<KEY>"]`, whatever its `owner` or `state`. A `pending` entry counts, because the crash may have come after the file was written.
