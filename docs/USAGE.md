# Usage

Run `tree-analyzer` with no arguments to open the TUI.

## Screens

| Tab | Purpose |
|---|---|
| Home | Menu, storage summary, last scan, safety notes |
| Explorer | Directory tree with size bars, treemap, top-20 and details |
| Cleanup | Smart Cleanup advice grouped by risk, with reasons |
| Duplicates | Content-verified duplicate groups |
| History | Previous scan snapshots |
| Settings | Workers, ASCII mode, permanent delete, update check |

## Keys

| Key | Action |
|---|---|
| `Up` / `Down` | Move |
| `Enter` / `Backspace` | Open / go to parent |
| `S` | Scan the selected folder |
| `P` | Type a path |
| `/` | Search |
| `Space` | Toggle a cleanup item (only SAFE / LOW) |
| `S` (in Cleanup) | Sort: largest, smallest, risk, path |
| `PgUp` / `PgDn`, `Home` / `End` | Jump through long lists |
| `Y` | Confirm a pending action (anything else cancels) |
| `Esc` | Back / quit |

Clicking works for the top tabs, menu items, drives, folders and cleanup items (in Explorer and Drives the first click selects, a second click opens). The mouse wheel scrolls the list without moving the selection; any key returns to it. `R` in Cleanup rescans; reopening Cleanup otherwise reuses the last result. The Settings: `D` deletes for good instead of using the trash (off by default), `U` turns the startup update check on or off. When a newer release exists Home shows a banner; `Y` downloads it and verifies its SHA-256. The Home screen shows a Benchmark panel: rescan the same folder after an update to see the speed change.

## Command line

```text
tree-analyzer scan <DIR>                         # scan and store a snapshot
tree-analyzer scan <DIR> --format json --output report.json
tree-analyzer cleanup                            # dry run (default)
tree-analyzer cleanup --apply                    # asks for confirmation; trash, or permanent if enabled in Settings
tree-analyzer duplicates
tree-analyzer report --format html --output report.html
tree-analyzer history
tree-analyzer settings --ascii                   # ASCII-only drawing
```

Run `tree-analyzer --help` for everything else.

## Environment

- `TREE_ANALYZER_HOME` - redirect home, cache, config and the scan index into a sandbox folder.
- `NO_COLOR` - disable colours.
