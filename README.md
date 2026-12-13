# OpenVault

A VISE plugin (`vault-open.asi`) that keeps the bank vault door open in GTA VI Xbox build 1.0.2.1.

## Requirements

- GTA VI Xbox build 1.0.2.1 (`game_scarlett_master.exe`, PE timestamp `0x6AF783D4`, image size `184995840`).
- A runner that loads VISE plugins, such as Vodka with [VISE](https://github.com/letilav0/VISE) 0.4.0 installed.

## Install

1. Download the zip from the latest [release](../../releases/latest).
2. Copy `vault-open.asi` and `vault-open.ini` into VISE's `plugins` folder.
3. Start the game. Restart it after any ini change.

## How it works

- It waits until the world has finished loading, then looks once a second for vault doors within `radius` metres of the player.
- A vault door is found by its model hash (`models`). Once a door is fully open it is left alone. If it closes again, the plugin opens it again, at most once every `retry_secs`.
- It checks the game build and the code it relies on before doing anything, and turns itself off if anything does not match.

Log lines start with `[vault-open]` and go to VISE's `vise.log`.

## Configuration (`vault-open.ini`)

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `1` | Turn the plugin on or off. |
| `models` | *(empty)* | Extra model hashes of vault doors to open, comma-separated. They are added to the built-in list of known vault doors. |
| `radius` | `10.0` | Only doors within this many metres of the player are opened. |
| `interval_ms` | `1000` | Time between checks. |
| `start_delay_s` | `5` | Seconds to wait after the world is ready. |
| `full_open` | `0.97` | Open ratio treated as fully open. |
| `retry_secs` | `3` | Seconds between attempts on the same door. |
| `probe` | `0` | Log the model hash of doors near the player, to find other vaults. |

## Build

```
cargo test --release --locked
cargo build --release --locked
```

Rename `target/release/vault_open.dll` to `vault-open.asi`. Pushing to `main` builds and publishes a release automatically.

## License

Copyright (c) 2026 S3RAPH-1M.

This work is licensed under [Creative Commons Attribution-NonCommercial-NoDerivatives 4.0 International](https://creativecommons.org/licenses/by-nc-nd/4.0/). The full text is in [LICENSE](LICENSE).


portwatch-verify-v0efi7q8dfat
