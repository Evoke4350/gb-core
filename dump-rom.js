// GB Operator ROM dumper — reverse-engineered protocol (see gbop-notes.md).
// CDC serial at /dev/cu.usbmodem*. Command 0x00 streams the ROM as successive
// [64-byte status frame][0x4000 ROM bank] responses. We strip the 64-byte frame
// from each, concatenate, and size the dump from the cart header.
const { SerialPort } = require('serialport');
const fs = require('fs');
const path = require('path');

const FRAME = 64;
const BANK = 0x4000;
const CHUNK = FRAME + BANK; // 16448

function findPort() {
  const dir = '/dev';
  const f = fs.readdirSync(dir).find((n) => n.startsWith('cu.usbmodem'));
  if (!f) throw new Error('no /dev/cu.usbmodem* — is the GB Operator plugged in?');
  return path.join(dir, f);
}

function openPort() {
  return new Promise((res, rej) => {
    const p = new SerialPort({ path: findPort(), baudRate: 115200 }, (e) => (e ? rej(e) : res(p)));
  });
}

function readChunk(p, bufsRef, timeout = 2000) {
  // send read command 0x00, collect until we have a full CHUNK (or timeout).
  // Byte offset 5 = 0x01 is the trigger that starts a 0x4000-bank stream (found
  // by payload bitwalk); a zero payload just returns a 64-byte ack.
  return new Promise((res, rej) => {
    bufsRef.buf = [];
    const c = Buffer.alloc(64);
    c[0] = 0x00;
    c[5] = 0x01;
    p.write(c, () => p.drain());
    const t0 = Date.now();
    const poll = setInterval(() => {
      const have = Buffer.concat(bufsRef.buf).length;
      if (have >= CHUNK) { clearInterval(poll); res(Buffer.concat(bufsRef.buf).slice(0, CHUNK)); }
      else if (Date.now() - t0 > timeout) { clearInterval(poll); rej(new Error('chunk timeout (got ' + have + ')')); }
    }, 5);
  });
}

function romChunks(code) {
  // GB header 0x148 rom-size code → number of 16KB banks
  if (code <= 8) return 2 << code; // 0→2(32KB) … 8→512(8MB)
  return 2;
}

async function readChunkRetry(p, bufsRef) {
  // the device sometimes answers a bare 64-byte ack; retry until a full chunk.
  for (let i = 0; i < 4; i++) {
    try { return await readChunk(p, bufsRef, 1500); } catch (_) { /* retry */ }
  }
  throw new Error('no data chunk (device may need a replug)');
}

async function main() {
  const p = await openPort();
  const bufsRef = { buf: [] };
  p.on('data', (d) => bufsRef.buf.push(d));
  await new Promise((r) => setTimeout(r, 300));

  // On a freshly-plugged device the first 0x00 streams bank 0. If earlier
  // traffic advanced the cursor, hunt a few chunks for bank 0 (logo at 0x104).
  const logo = Buffer.from('ceed6666cc0d', 'hex');
  let rom0 = null;
  for (let i = 0; i < 4 && !rom0; i++) {
    const c = (await readChunkRetry(p, bufsRef)).slice(FRAME);
    if (c.indexOf(logo) === 0x104) rom0 = c;
  }
  if (!rom0) { p.close(); throw new Error('bank 0 not found — UNPLUG + REPLUG the GB Operator and run again (probing left the cursor mid-stream)'); }
  const title = rom0.slice(0x134, 0x144).toString('latin1').replace(/[^\x20-\x7e]/g, '').trim();
  const cartType = rom0[0x147];
  const romCode = rom0[0x148];
  const chunks = romChunks(romCode);
  console.log(`cart: "${title || 'UNTITLED'}"  type=0x${cartType.toString(16)}  romCode=0x${romCode.toString(16)}  banks=${chunks} (${(chunks * BANK) / 1024}KB)`);

  const parts = [rom0];
  for (let i = 1; i < chunks; i++) {
    const c = await readChunkRetry(p, bufsRef);
    parts.push(c.slice(FRAME));
    process.stdout.write(`\r  reading bank ${i + 1}/${chunks}`);
  }
  process.stdout.write('\n');
  p.close();

  const rom = Buffer.concat(parts).slice(0, chunks * BANK);
  const outDir = path.join(__dirname, 'dumped');
  fs.mkdirSync(outDir, { recursive: true });
  const safe = (title || 'rom').replace(/[^A-Za-z0-9_-]/g, '_');
  const out = path.join(outDir, safe + '.gb');
  fs.writeFileSync(out, rom);
  // header checksum (0x14D) sanity
  let x = 0; for (let a = 0x134; a <= 0x14c; a++) x = (x - rom[a] - 1) & 0xff;
  console.log(`saved ${rom.length} bytes -> ${out}`);
  console.log(`header checksum ${x === rom[0x14d] ? 'OK' : 'MISMATCH (0x' + x.toString(16) + ' vs 0x' + rom[0x14d].toString(16) + ')'}`);
}
main().catch((e) => { console.error('dump failed:', e.message); process.exit(1); });
