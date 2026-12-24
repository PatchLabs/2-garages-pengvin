# 2-garages-pengvin

A Linux / [PengVIn](https://github.com/PengVIn) port of the *two-car-garages*
concept for the leaked GTA VI build 1.0.2.1: double (and explore tripling) the
number of cars each garage can hold, by editing game data and delivering it
through PengVIn's native mod ABI.

> **Status: feasibility probe.** Before any garage edit ships, a watcher probe
> (below) determines whether the two data files that control garage capacity are
> individually interceptable on PengVIn, or are read as opaque blobs out of the
> 20 GB `story000.rpf`. The answer decides the delivery mechanism.

## How it works (the plan)

Garage capacity is driven by two game-data files:

- `catalog_sp.zmt` — maps each property to a garage container and a `garage_0N`
  template (`garage_01` = 1 spot, `garage_02` = 2 spots).
- `realestate_data.zmt` — holds the `slotid_vehicle_N` parking-spot coordinates.

The Windows *two-car-garages* mod flips `garage_01` → `garage_02` and adds a
second spot, then serves edited `.rpf` archives through a Windows mod loader.
PengVIn has no such loader, but it does expose
`WorldApi::register_vfs_override(path_suffix, offset, data, len)` and a
file-watcher API. This project reproduces the same effect natively:

1. **Watcher probe** (`watcher/`) — records every file path the title opens, to
   learn whether `catalog_sp.zmt` / `realestate_data.zmt` are opened by an
   interceptable path or read as blobs. *Go/no-go gate.*
2. **Garage edit** (future) — extract + edit the `.zmt` files (template flip +
   second spot, reusing the recorded coordinates from two-car-garages'
   `garages.json`), and serve them via `register_vfs_override` / vise-vfs.

## Repository layout

```
2-garages-pengvin/
├── Cargo.toml          # workspace (members: sdk + watcher)
├── sdk/pengvin-mod/    # vendored PengVIn mod ABI (v0.2.3, GPL-3.0-or-later)
└── watcher/            # observation-only file-open probe
    ├── Cargo.toml
    ├── mod.toml
    └── src/lib.rs
```

The PengVIn mod SDK is **vendored** under `sdk/pengvin-mod/` so this repo builds
self-contained, without a PengVIn source tree. It is a copy of the SDK from the
PengVIn mod-browser source (std-only, no dependencies). Re-sync it when the
upstream SDK changes.

## Building

Requires a Rust toolchain (tested with rustc 1.98, edition 2024).

```sh
cargo build --release          # or: cargo build --profile quick  (faster iteration)
```

The watcher builds to `target/release/libtwocar_watcher.so`.

## Installing the watcher

Copy the built library and manifest into the PengVIn mods directory:

```sh
mkdir -p ~/.local/share/PengVIn/mods/twocar-watcher
cp target/release/libtwocar_watcher.so ~/.local/share/PengVIn/mods/twocar-watcher/
cp watcher/mod.toml ~/.local/share/PengVIn/mods/twocar-watcher/
```

`mod.toml` sets `enabled = true`, so it loads on the next game start (a
`.pengvin/state.toml` entry would override this; there is none by default).

## Running the probe

1. Start the game (via the `pengvin gui` desktop entry) and load a save.
2. Drive around for a minute or two (visit a garage / property menu if you can).
3. Quit. The log is at
   `~/.local/share/PengVIn/mods/twocar-watcher/watcher-opened.log`
   (or `~/.local/share/PengVIn/watcher-opened.log`, or `/tmp/...` as fallback).
4. Search it for the decisive paths:

   ```sh
   grep -iE 'catalog|realestate|story000|\.zmt|script_data|itemdatabase' \
     ~/.local/share/PengVIn/mods/twocar-watcher/watcher-opened.log
   ```

   - If `catalog_sp.zmt` / `realestate_data.zmt` (or their `.rpf` containers)
     appear with their own paths → **interceptable**; the data-edit route works.
   - If only `story000.rpf` appears → they are read as blobs; we'd need
     whole-archive replacement instead.

The probe is observation-only (`on_open` never claims a file), so it cannot
perturb reads or crash the game. Remove it by deleting its mods directory.

## License

GPL-3.0-or-later, matching the vendored PengVIn mod ABI SDK.