# Contributing

**Pull requests are not accepted for now.** There is no capacity to review them. You are free to
fork DigiWinds and change it as you like, under its [licence](LICENSE).

Reports from people who play are welcome as issues: say which controller, which computer and which
sound. They are read as time allows, and an answer is not promised.

## Working on a copy

These are the checks the project runs:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
scripts/build-web.sh
```

`dw-sound` listens on this machine only, unless started with `--lan`; see
[network and security](Documentation/web-app.md#network-and-security).
