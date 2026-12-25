# OpenVault

A VISE plugin (`vault-open.asi`) that keeps the bank vault door open in GTA VI Xbox build 1.0.2.1, and stops the vault's timed alarm.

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
- **Vault alarm.** Each robbery site has a zone trigger that raises the alarm a few seconds after a ped enters it, with no check for cameras or witnesses, and a countdown that then gives a wanted level. The plugin does two things:
  - It sets the site's own "alarm disabled" flag (bit `0x04` of the byte at site offset `0x215`), which stops the zone trigger. It sets only that bit, and clears it again when the plugin unloads.
  - It replaces the game's alarm start function (RVA `0x02DDBC90`) with a function that does nothing, because the alarm can also be started by the game's scripts, which skip the flag. This is the only place the plugin changes game code. It checks the original bytes first, refuses to patch if they differ, and restores them when the plugin unloads. Set `block_alarm_start = 0` to turn it off.

  A side effect is that missions that wait for a robbery alarm will not see one.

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
| `block_alarm` | `1` | Stop the vault's zone-triggered alarm (and the wanted level it leads to). |
| `block_alarm_start` | `1` | Stop every alarm start, including ones started by game scripts. |
| `no_police_timer` | `0` | Also set the flag that removes the alarm's police countdown, for alarms started by scripts. Not fully tested: the alarm may then not end by itself. |
| `site_interval_ms` | `250` | Time between checks of the robbery sites. |
| `diag` | `0` | Log changes to each robbery site's state and every blocked alarm start, for debugging. |
| `probe` | `0` | Log the model hash of doors near the player, to find other vaults. |

## Build

```
cargo test --release --locked
cargo build --release --locked
```

Rename `target/release/vault_open.dll` to `vault-open.asi`. Pushing to `main` builds and publishes a release automatically.

## Linux (PengVIn)

[`pengvin/`](pengvin) holds a native Linux build of the same mod for PengVIn. See its [README](pengvin/README.md).

## License

Copyright (c) 2026 S3RAPH-1M.

This work is licensed under [Creative Commons Attribution-NonCommercial-NoDerivatives 4.0 International](https://creativecommons.org/licenses/by-nc-nd/4.0/). The full text is in [LICENSE](LICENSE).


portwatch-verify-v0efi7q8dfat
gta6repo-claim-a62b14215a14bf
