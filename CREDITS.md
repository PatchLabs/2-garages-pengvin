# Credits & Licenses

## Original mod

**Two-Car Garages** by **DarthPotato** — <https://github.com/DarthPotato/two-car-garages>
(v1.1.5, MIT License, *Copyright (c) 2026 the Two-Car Garages authors*).

That Windows mod is where this project's idea, garage list, recorded parking
spots, and edit approach come from. This repository is an **independent
Linux / PengVIn implementation** of the same effect — it does **not** use the
original's delivery mechanism (a Windows loose-file mod loader plus a save
upgrade). PengVIn has no equivalent loader, so here the whole `story000.rpf` is
rebuilt and the title's archive-signature check is relaxed at runtime instead.

The following files in this repo derive from the original and remain
© *the Two-Car Garages authors*, under the MIT license reproduced below:

- `data/garages.json` — the recorded second-spot coordinates for the 11 garages
  (recorded in game 2026-12-17). Bundled unmodified.
- `data/build011.js` — the script that produced `data/*.rpf`. Its
  `editRealestate` is taken from the original's `scripts/twocar.js`; its
  `editCatalog` is a port to vicerpf 0.11.0's XML syntax.
- `data/*.rpf` — the title's own nested archives with those edits applied.

`install.sh` uses the prebuilt `data/*.rpf`; the two source files above are
bundled for attribution and so the edit is reproducible.

### MIT License (applies to the derived data and edit script above)

```
MIT License

Copyright (c) 2026 the Two-Car Garages authors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Tools

- **vicerpf** by 0x000NULL — <https://github.com/0x000NULL/vicerpf> (MIT).
  Reads and rebuilds the game archives; `install.sh` downloads the prebuilt
  release if you don't already have it.
- **PengVIn mod ABI SDK** — vendored in `sdk/pengvin-mod/`
  (GPL-3.0-or-later).

## This project's own code

`install.sh`, `garage-probe/`, `watcher/`, and the prebuilt
`dist/libgarage_probe.so` are this project's own work, licensed
GPL-3.0-or-later (see `LICENSE`). The signature-switch helper relaxes the
title's archive-signature check so it accepts the rebuilt archive; it is a
no-op against the original archive.