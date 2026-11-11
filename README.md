# Game Anatomy

Compute RetroAchievements-compatible MD5 hashes from disc/games images using
RetroAchievements-compatible MD5 hashes.

## CLI

Requires Rust with edition 2024 support.

```sh
cargo run --release -- "game.iso"
```

Prints the lowercase MD5. Errors go to stderr with a nonzero exit status.
Accepts ISO, BIN, CUE, MDF, PSP PBP, SNES ROMs, NES/Famicom `.nes`/`.fds` files,
Nintendo DS `.nds` ROMs, and generic `.img` images.
For MDS/MDF pairs, pass the MDF.

## Python

Build the Linux extension with Rust and Make, then add its output to `PYTHONPATH`:

```sh
make -C bindings/python
export PYTHONPATH="$PWD/bindings/python/out${PYTHONPATH:+:$PYTHONPATH}"
```

The default build targets x86-64 Linux and CPython 3.11+.

```python
from game_anatomy import game_info, generate_hash

md5 = generate_hash("game.iso")  # also accepts pathlib.Path
info = game_info("game.iso")
# {
#     "platform": "ps2",
#     "serial": "SLUS_208.31",
#     "identity_md5": "5a3355677a9bd77143904deb8b8ee893",
#     "retroachievements_platform_id": 21,
# }
```

Serial text is returned without normalization, or `None` when unavailable.
Hashing failures raise `RuntimeError`. No RetroAchievements account or game
lookup is performed; the platform ID is a console ID, not a game ID.
Generic `.img` images report platform `"unknown"`, serial `None`, and console ID 0.

## Rust

`game_anatomy::generate_hash(&Path)` returns the hash;
`game_anatomy::game_info(&Path)` returns the hash and metadata.

## Platforms compatibility TODO

5255 of 12194 games with achievements are supported:
```text
████████▋░░░░░░░░░░░ 43.1%
```

| TODO | Platform (RA ID) | Games with achievements |
| --- | --- | ---: |
| [x] | SNES / Super Famicom (3) | [1,198](https://retroachievements.org/system/3-snes-super-famicom/games) |
| [x] | NES / Famicom (7) | [1,129](https://retroachievements.org/system/7-nes-famicom/games) |
| [x] | PlayStation 2 (21) | [961](https://retroachievements.org/system/21-playstation-2/games) |
| [x] | PlayStation (12) | [919](https://retroachievements.org/system/12-playstation/games) |
| [ ] | Game Boy Advance (5) | [782](https://retroachievements.org/system/5-game-boy-advance/games) |
| [x] | Nintendo DS (18) | [688](https://retroachievements.org/system/18-nintendo-ds/games) |
| [ ] | Mega Drive / Genesis (1) | [617](https://retroachievements.org/system/1-genesis-mega-drive/games) |
| [ ] | Arcade (27) | [543](https://retroachievements.org/system/27-arcade/games) |
| [ ] | Nintendo 64 (2) | [517](https://retroachievements.org/system/2-nintendo-64/games) |
| [ ] | Game Boy (4) | [516](https://retroachievements.org/system/4-game-boy/games) |
| [ ] | Game Boy Color (6) | [423](https://retroachievements.org/system/6-game-boy-color/games) |
| [ ] | Wii (19) | [303](https://retroachievements.org/system/19-wii/games) |
| [ ] | GameCube (16) | [248](https://retroachievements.org/system/16-gamecube/games) |
| [ ] | Atari 2600 (25) | [209](https://retroachievements.org/system/25-atari-2600/games) |
| [ ] | Sega Saturn (39) | [186](https://retroachievements.org/system/39-saturn/games) |
| [ ] | Master System (11) | [184](https://retroachievements.org/system/11-master-system/games) |
| [ ] | Game Gear (15) | [167](https://retroachievements.org/system/15-game-gear/games) |
| [ ] | Dreamcast (40) | [148](https://retroachievements.org/system/40-dreamcast/games) |
| [ ] | PC Engine / TurboGrafx-16 (8) | [142](https://retroachievements.org/system/8-pc-engine-turbografx-16/games) |
| [ ] | MSX (29) | [141](https://retroachievements.org/system/29-msx/games) |
| [ ] | Apple II (38) | [110](https://retroachievements.org/system/38-apple-ii/games) |
| [ ] | Famicom Disk System (81) | [107](https://retroachievements.org/system/81-famicom-disk-system/games) |
| [ ] | Arduboy (71) | [106](https://retroachievements.org/system/71-arduboy/games) |
| [ ] | SG-1000 (33) | [98](https://retroachievements.org/system/33-sg-1000/games) |
| [ ] | Sega CD (9) | [89](https://retroachievements.org/system/9-sega-cd/games) |
| [ ] | Amstrad CPC (37) | [85](https://retroachievements.org/system/37-amstrad-cpc/games) |
| [ ] | PC-8800 (47) | [84](https://retroachievements.org/system/47-pc-8000-8800/games) |
| [ ] | PC Engine CD / TurboGrafx-CD (76) | [82](https://retroachievements.org/system/76-pc-engine-cd-turbografx-cd/games) |
| [ ] | Watara Supervision (63) | [76](https://retroachievements.org/system/63-watara-supervision/games) |
| [ ] | Nintendo DSi (78) | [74](https://retroachievements.org/system/78-nintendo-dsi/games) |
| [ ] | WASM-4 (72) | [65](https://retroachievements.org/system/72-wasm-4/games) |
| [ ] | WonderSwan (53) | [58](https://retroachievements.org/system/53-wonderswan/games) |
| [ ] | ColecoVision (44) | [49](https://retroachievements.org/system/44-colecovision/games) |
| [ ] | Uzebox (80) | [47](https://retroachievements.org/system/80-uzebox/games) |
| [ ] | Virtual Boy (28) | [45](https://retroachievements.org/system/28-virtual-boy/games) |
| [ ] | Atari 7800 (51) | [44](https://retroachievements.org/system/51-atari-7800/games) |
| [ ] | Intellivision (45) | [44](https://retroachievements.org/system/45-intellivision/games) |
| [ ] | Neo Geo CD (56) | [44](https://retroachievements.org/system/56-neo-geo-cd/games) |
| [ ] | Neo Geo Pocket (14) | [43](https://retroachievements.org/system/14-neo-geo-pocket/games) |
| [ ] | 3DO (43) | [42](https://retroachievements.org/system/43-3do-interactive-multiplayer/games) |
| [ ] | Atari Lynx (13) | [42](https://retroachievements.org/system/13-atari-lynx/games) |
| [x] | PlayStation Portable (41) | [360](https://retroachievements.org/system/41-psp/games) |
| [ ] | Pokemon Mini (24) | [40](https://retroachievements.org/system/24-pokemon-mini/games) |
| [ ] | Fairchild Channel F (57) | [37](https://retroachievements.org/system/57-fairchild-channel-f/games) |
| [ ] | Interton VC 4000 (74) | [37](https://retroachievements.org/system/74-interton-vc-4000/games) |
| [ ] | Sega 32X (10) | [37](https://retroachievements.org/system/10-32x/games) |
| [ ] | Mega Duck (69) | [35](https://retroachievements.org/system/69-mega-duck/games) |
| [ ] | Vectrex (46) | [35](https://retroachievements.org/system/46-vectrex/games) |
| [ ] | Arcadia 2001 (73) | [33](https://retroachievements.org/system/73-arcadia-2001/games) |
| [ ] | Magnavox Odyssey 2 (23) | [32](https://retroachievements.org/system/23-magnavox-odyssey-2/games) |
| [ ] | Elektor TV Games Computer (75) | [30](https://retroachievements.org/system/75-elektor-tv-games-computer/games) |
| [ ] | Atari Jaguar (17) | [24](https://retroachievements.org/system/17-atari-jaguar/games) |
| [ ] | PC-FX (49) | [21](https://retroachievements.org/system/49-pc-fx/games) |
| [ ] | Atari Jaguar CD (77) | [18](https://retroachievements.org/system/77-atari-jaguar-cd/games) |
| [ ] | Commodore 64 (30) | [0](https://retroachievements.org/system/30-commodore-64/games) |
| [ ] | MS-DOS (26) | [0](https://retroachievements.org/system/26-dos/games) |
| [ ] | Nintendo 3DS (62) | [0](https://retroachievements.org/system/62-nintendo-3ds/games) |
| [ ] | Oric (32) | [0](https://retroachievements.org/system/32-oric/games) |
| [ ] | PlayStation 3 (82) | [0](https://retroachievements.org/system/82-playstation-3/games) |
| [ ] | Super Cassette Vision (55) | [0](https://retroachievements.org/system/55-super-cassette-vision/games) |
| [ ] | TI-83 (79) | [0](https://retroachievements.org/system/79-ti-83/games) |
| [ ] | TIC-80 (65) | [0](https://retroachievements.org/system/65-tic-80/games) |
| [ ] | ZX Spectrum (59) | [0](https://retroachievements.org/system/59-zx-spectrum/games) |
