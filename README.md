# gb-core

A from-scratch **Game Boy (DMG) emulator written in Rust and compiled to
WebAssembly**, with a tiny browser front-end — plus a **reverse-engineered ROM
dumper for the Epilogue [GB Operator](https://www.epilogue.co/)**.

Two halves, both built from nothing:

- **`gb-core/`** — the emulator core in Rust (`no_std`, raw C-ABI, no
  `wasm-bindgen`): LR35902 CPU, MMU + MBC1/3/5, scanline PPU (background,
  window, sprites), timer, joypad, and a 4-channel APU (two pulse + wave +
  noise). The CPU is verified against Blargg's `cpu_instrs` test ROM (all 11
  sub-tests pass).
- **`dump-rom.js`** — a ROM dumper for the GB Operator, from a protocol
  reverse-engineered over its USB-serial interface (see
  [`gbop-notes.md`](gbop-notes.md)).

## Play

```bash
npm run serve          # serves the player at http://localhost:8242
```

Open it, drop a `.gb` ROM onto the screen (or click to pick one). Controls:
arrows = d-pad, **X** = A, **Z** = B, **Enter** = Start, **Shift** = Select.
Click or press a key once to enable sound (browser autoplay policy).

You can also auto-load a served ROM: `http://localhost:8242/?rom=<file>`.

## Build the core

Needs Rust with the wasm target:

```bash
rustup target add wasm32-unknown-unknown
./build.sh             # cargo build --release + copies the .wasm into public/
```

A prebuilt `public/gb_core.wasm` is checked in so `npm run serve` works without
a Rust toolchain.

## Dump a cartridge (GB Operator)

Plug in the GB Operator with a cart, then:

```bash
npm install            # pulls `serialport`
npm run dump           # -> dumped/<title>.gb
```

Notes / gotchas (protocol in [`gbop-notes.md`](gbop-notes.md)): the read is a
64-byte command `[0]=0x00, [5]=0x01` that streams `[64-byte frame][16 KB bank]`
per call; a **fresh plug** starts at bank 0. There is no software reset, so if a
dump comes out misaligned, unplug/replug and try again.

## Test the CPU

```bash
npm test               # runs Blargg's cpu_instrs headless (needs testroms/cpu_instrs.gb)
```

Fetch the test ROM first (not redistributed here):

```bash
mkdir -p testroms && curl -sL -o testroms/cpu_instrs.gb \
  https://raw.githubusercontent.com/retrio/gb-test-roms/master/cpu_instrs/cpu_instrs.gb
```

## Status / limitations

- DMG (original Game Boy) only — no Game Boy Color palettes / double-speed yet.
- Cartridge mappers: none, MBC1, MBC3, MBC5. No RTC.
- Cycle timing is instruction-granular (good enough to run games; not sub-cycle
  accurate).

## Legal

Dump and emulate only cartridges **you own**. This project ships no game ROMs.
The reverse-engineering notes exist for interoperability and personal backup.

## License

MIT — see [LICENSE](LICENSE).
