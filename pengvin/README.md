# Open Vault

Opens nearby bank vault doors and stops the vault's timed alarm. This is the native Linux build of [OpenVault](https://github.com/S3RAPH-1M/OpenVault) for PengVIn, by S3RAPH-1M.

Only title build 1.0.2.1 is supported. On any other build the mod turns itself off.

## Settings

The main settings are on PengVIn's Mods page and apply while you play. Switching the mod off there also undoes what it changed.

For the rest, put a copy of [`vault-open.ini`](https://github.com/S3RAPH-1M/OpenVault/blob/main/vault-open.ini) in the mod's data folder (`.pengvin/data/open-vault/` in your mods folder) and restart. The keys are the same as on Windows. A setting changed on the Mods page wins over the ini.

One difference from Windows: `diag = 1` logs the state of each robbery site, but not each blocked alarm start.

## Build

```
cargo test --release --locked --manifest-path pengvin/Cargo.toml
cargo build --release --locked --manifest-path pengvin/Cargo.toml
```

This needs Rust 1.98 or later. The library is `pengvin/target/release/libopen_vault.so`; install it next to `mod.toml` in a folder named `open-vault`.

`src/sigs.rs` and `vault-open.ini` from the repository root are built in, so there is one copy of each. When an address or a default changes in the Windows plugin's `src/lib.rs`, change it in `pengvin/src/lib.rs` too, and keep the version the same in `Cargo.toml`, `pengvin/Cargo.toml`, `pengvin/Cargo.lock` and `pengvin/mod.toml`.

## License

The same as OpenVault: Copyright (c) 2026 S3RAPH-1M, [CC BY-NC-ND 4.0](LICENSE). `vendor/pengvin-mod` is PengVIn's mod interface, under its own [MIT license](vendor/pengvin-mod/LICENSE).
