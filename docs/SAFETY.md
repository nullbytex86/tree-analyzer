# Safety model

Tree Analyzer is a *cleanup assistant*, not an auto-cleaner. These rules are enforced in code and covered by tests that run only on `tempfile` fixtures.

## Risk classes

| Class | Meaning | Can be applied? |
|---|---|---|
| **SAFE** | Old `.tmp`/`.temp` files in recognised temporary folders (older than 7 days, single hard link, known file identity) | Yes, after explicit confirmation |
| **LOW RISK** | Old files (30+ days) inside recognised application/package caches (browser, shader, pip, npm, NuGet, cargo...) that are regenerated on demand | Yes, after explicit confirmation |
| **REVIEW REQUIRED** | Old installers, crash reports, generated build/dependency folders, very large old files | No - shown with reason and consequence only |
| **PROTECTED** | System paths, symlinks, reparse points, user-content folders | Never offered |

Classification is local and deterministic: path rules + age + size. No AI, no heuristics that "guess".

## Guarantees

1. Nothing is deleted automatically. Every item starts **unchecked**.
2. Applying requires selecting items and a second explicit confirmation (`y` in the TUI, typing `yes` in the CLI).
3. Files go to the **system trash / Recycle Bin** by default. Settings `D` ("Delete for good") switches to permanent deletion after the same re-validation and confirmation; items still start unchecked. If the trash operation fails, the error is shown and the file is left untouched - there is **no permanent-delete fallback**.
4. Immediately before acting, identity (file id), size, modification time and link count are re-validated. Any change skips the item.
5. Symlinks and Windows reparse points are neither followed during scans nor accepted as candidates.
6. `tree-analyzer cleanup` is a dry run unless `--apply` is passed.

## Known limits

- Path-based APIs cannot fully rule out a hostile local process swapping a path between validation and the OS trash call. Do not use this tool as a security boundary.
- Allocated ("on disk") size depends on platform/filesystem. Where it is unknown the UI says so instead of guessing.
- Trash behaviour depends on the desktop session (Linux) and Recycle Bin configuration (Windows).