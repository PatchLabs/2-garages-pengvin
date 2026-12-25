# Two-Car Garages

![Two cars parked in one garage — the second spot doing its job](docs/two-car-garage.png)

Doubles the cars each story-mode garage can hold — from one to two — for the
title build **1.0.2.1**, on Linux via [PengVIn](https://github.com/PengVIn).

Each of the **11 one-car garages** gets a second parking spot — **11 extra
spots in total** — so you can own and keep 11 more cars at the same time. Both
spots are real garage slots: the game counts, parks, and reloads a car in
either one natively (no synthetic state), and the second spot is retrievable
through **Scooter Bros** just like the first.

> **Based on** the *Two-Car Garages* concept, recorded garage spots, and edit
> approach by **DarthPotato** —
> <https://github.com/DarthPotato/two-car-garages> (MIT). This is an independent
> Linux / PengVIn implementation of the same effect; see [Credits](#credits).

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
./uninstall.sh /path/to/your/game-folder
```

`uninstall.sh` reverts both halves of the mod in the safe order — the archive
goes back first, the helper last — and repairs a stranded install (see below).
The manual equivalent:

```sh
rm   "<game>/pack/story000/story000.rpf"
mv   "<game>/pack/story000/story000.rpf.orig" "<game>/pack/story000/story000.rpf"
rm -rf ~/.local/share/PengVIn/mods/two-car-garages
```

`story000.rpf.orig` is your untouched archive, kept by a *rename* — it costs no
extra disk (the ~20 GB is the rebuilt archive, which exists either way). It is
also what makes the revert above a one-liner, and what a re-run of the installer
uses as its clean source. Once you've confirmed the mod works you may delete it
to reclaim the space — but then reverting means restoring the original archive
yourself, and `install.sh` will refuse to run again without it.

### If the game crashes at the menu

The mod lives in two places that know nothing about each other: the rebuilt
archive (the `story000.rpf` symlink) and the signature-switch helper mod. If
the helper is ever removed or disabled — toggled off in PengVIn, dropped by a
mods-folder cleanup, lost in an update — while the symlink is still active, the
title's archive-signature check fails and the game traps at the menu within
seconds, every launch. That state is *stranded*: the game still boots the
rebuilt archive, but nothing relaxes the signature check anymore.

The fix is always the same — put the original archive back:

```sh
./uninstall.sh /path/to/your/game-folder
```

It reverts both halves and also repairs a stranded install. Never remove the
helper alone while `story000.rpf` is still a symlink.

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
├── data/             # edited nested archives + the source data/build script
│   ├── garages.json  #   recorded spots (from DarthPotato's mod, MIT)
│   ├── build011.js   #   edit script (adapted from twocar.js, MIT)
│   └── *.rpf         #   the rebuilt catalog_sp + realestate archives
├── dist/             # prebuilt signature-switch helper (.so + mod.toml)
├── garage-probe/     # source of the signature-switch helper (+ diagnostics)
├── watcher/          # file-read diagnostic used during development
├── sdk/pengvin-mod/  # vendored PengVIn mod ABI (GPL-3.0-or-later)
├── docs/             # README screenshot
└── CREDITS.md        # full attribution + license notices
```

## Credits

- **Original concept, recorded garage spots, and edit approach:**
  [DarthPotato / Two-Car Garages](https://github.com/DarthPotato/two-car-garages)
  (MIT). The 11 garages, their `garage_01 → garage_02` flip, the recorded
  second-spot coordinates (`data/garages.json`), and the real-estate edit
  (`data/build011.js`, adapted from their `twocar.js`) all come from that mod.
  This repo is an independent Linux / PengVIn implementation of the same effect —
  different delivery (a full-archive rebuild + signature switch, since PengVIn
  has no Windows-style loose-file loader), and no save editing needed.
- **vicerpf** by 0x000NULL (MIT): archive read/rebuild used by the installer.
- **PengVIn mod ABI SDK** (GPL-3.0-or-later): vendored in `sdk/`.

Full attribution and license notices: [CREDITS.md](CREDITS.md).

## License

This project's own code (`install.sh`, `garage-probe/`, `watcher/`, `dist/`) is
**GPL-3.0-or-later**, matching the vendored PengVIn mod ABI SDK (see `LICENSE`).
The derived data and edit script (`data/garages.json`, `data/build011.js`) remain
© the Two-Car Garages authors under **MIT** — see [CREDITS.md](CREDITS.md).