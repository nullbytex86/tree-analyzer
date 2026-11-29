## What and why

<!-- Short description of the change and the motivation. -->

## Checklist

- [ ] `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` pass
- [ ] Safety-sensitive changes have regression tests that use `tempfile` fixtures only
- [ ] No private paths, usernames, scan databases or personal data in the diff
- [ ] Docs / CHANGELOG updated if behaviour changed