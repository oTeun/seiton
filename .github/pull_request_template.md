Closes #

## What changed

<!-- What this PR does and why, in a few sentences. One issue per PR (CONTRIBUTING.md). -->

## How to test

<!--
Every place in the app where the change can be tried by hand, as page > control > menu path.
For example: "Anime List > Watching > right-click an entry > Remove...".
If there is nothing to see, write "Not user-visible: ..." and say how it is covered instead.
-->

## Checklist

- [ ] `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and
      `cargo test --workspace` pass
- [ ] Follows AGENTS.md (crate boundaries, edits through the store, theme tokens, no new polling)
- [ ] Schema changes are a new migration; `THIRD_PARTY_NOTICES.md` regenerated if dependencies changed
- [ ] `docs/FEATURES.md` updated if a feature's status changed
