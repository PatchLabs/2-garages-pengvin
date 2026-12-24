# Two-Car Garages

Doubles the cars each story-mode garage can hold — from one to two — for the
title build **1.0.2.1**, on Linux via [PengVIn](https://github.com/PengVIn).

Each of the 11 garages gets a second parking spot, and the game counts, parks,
and reloads both cars natively (no synthetic state).

## Requirements

- **The game, build 1.0.2.1** (the leaked build this targets). Other builds will
  not match — the data edits are pinned to this one.
- **PengVIn** installed (the mod loader).
- **Linux x86_64**, ~**20 GB** free disk (the rebuilt archive), and internet on
  first run (the installer fetches a one-time ~10 MB `vicerpf` tool if you don't
  already have it). No Rust toolchain needed.

## Install

```sh
git clone https://github.com/PatchLabs/2-garages-pengvin
cd 2-garages-pengvin
./install.sh /path/to/your/game-folder
```

`/path/to/your/game-folder` is the directory that contains `pack/` and
`game_scarlett_master.exe`. Omit it and the script will prompt for it.

That's it. The installer:

1. **Rebuilds `story000.rpf`** with the garage edits (a ~20 GB step, a few
   minutes) → `story000-2car.rpf`.
2. **Swaps it in** with a symlink, keeping your original untouched as
   `story000.rpf.orig`.
3. **Installs the signature-switch helper** so the title accepts the rebuilt
   archive.

Then launch the game through PengVIn and load your save.

## Revert

```sh
rm   "<game>/pack/story000/story000.rpf"
mv   "<game>/pack/story000/story000.rpf.orig" "<game>/pack/story000/story000.rpf"
rm -rf ~/.local/share/PengVIn/mods/two-car-garages
```

## How it works

Garage capacity is driven by two game-data files packed inside the 20 GB
`story000.rpf`:

- `catalog_sp.zmt` — maps each property to a garage template (`garage_01` = 1
  spot, `garage_02` = 2 spots). The edit flips 11 garages `garage_01` →
  `garage_02`.
- `realestate_data.zmt` — holds the `slotid_vehicle_N` parking-spot coordinates.
  The edit adds the second (`vehicle_1`) spot to each garage.

The edited files are re-packed into their nested archives (`data/`) and merged
back into `story000.rpf` with [vicerpf](https://github.com/0x000NULL/vicerpf).
Because a rebuilt archive carries a different signature, the **signature-switch
helper** (`dist/`, built from the `garage-probe` source) relaxes the title's
signature check at load so it accepts the rebuild. It is a no-op against the
original archive, and its diagnostics stay dormant unless invoked.

## Repository layout

```
2-garages-pengvin/
├── install.sh        # one-command installer
├── data/             # edited nested archives (catalog_sp + realestate)
├── dist/             # prebuilt signature-switch helper (.so + mod.toml)
├── garage-probe/     # source of the signature-switch helper (+ diagnostics)
├── watcher/          # file-read diagnostic used during development
└── sdk/pengvin-mod/  # vendored PengVIn mod ABI (GPL-3.0-or-later)
```

## License

GPL-3.0-or-later, matching the vendored PengVIn mod ABI SDK.