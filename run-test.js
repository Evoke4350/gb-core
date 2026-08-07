// Headless CPU test: run a Blargg test ROM in the wasm core and read the serial
// output (Blargg reports "Passed"/"Failed" over the link port, which the core
// captures). No browser needed.
const fs = require('fs');
const path = require('path');

async function main() {
  const romPath = process.argv[2] || path.join(__dirname, 'testroms/cpu_instrs.gb');
  const wasmPath = path.join(__dirname, 'gb-core/target/wasm32-unknown-unknown/release/gb_core.wasm');
  const wasm = fs.readFileSync(wasmPath);
  const { instance } = await WebAssembly.instantiate(wasm, {});
  const ex = instance.exports;
  const mem = ex.memory;

  const rom = fs.readFileSync(romPath);
  new Uint8Array(mem.buffer, ex.rom_buffer(), rom.length).set(rom);
  ex.load_rom(rom.length);

  const readSerial = () => {
    const len = ex.serial_len();
    return Buffer.from(new Uint8Array(mem.buffer, ex.serial_ptr(), len)).toString('latin1');
  };

  const MAX_FRAMES = Number(process.argv[3] || 8000);
  let out = '';
  for (let i = 0; i < MAX_FRAMES; i++) {
    ex.step_frame();
    out = readSerial();
    if (/Passed|Failed/i.test(out)) break;
  }
  process.stdout.write('--- serial output ---\n' + out + '\n---------------------\n');
  if (/Passed/i.test(out)) { console.log('RESULT: PASSED'); process.exit(0); }
  else if (/Failed/i.test(out)) { console.log('RESULT: FAILED'); process.exit(1); }
  else { console.log('RESULT: NO RESULT (ran ' + MAX_FRAMES + ' frames)'); process.exit(2); }
}
main().catch((e) => { console.error(e); process.exit(3); });
