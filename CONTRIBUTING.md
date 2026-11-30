# Contributing to ZipFlight

ZipFlight is licensed under AGPL-3.0-or-later.

## Before your first pull request

Contributions are accepted under a contributor licence agreement (CLA). It lets the project
offer ZipFlight under other terms in the future while your contribution stays available under
the AGPL. The agreement text is not final yet; until it is, please open an issue before sending
a pull request.

## Development

```bash
cargo test                      # core crates
cargo clippy --all-targets      # lints
cargo fmt --all                 # formatting

cd app && npm install           # desktop app (needs the Tauri system libraries)
npm run tauri dev
```

Every source file starts with `SPDX-License-Identifier: AGPL-3.0-or-later`.
New dependencies must have a licence listed in `deny.toml`.
