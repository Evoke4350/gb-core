# GB Operator (Epilogue) protocol — reverse-engineering notes

Device: VID 0x1D50, PID 0x6018, "GB Operator" by "Epilogue". CDC-ACM serial.
- Interface 0: CDC comm (interrupt IN 0x82) — claimed by macOS driver (not claimable).
- Interface 1: CDC data — bulk OUT 0x01 / bulk IN 0x81. Exposed as /dev/cu.usbmodem<serial>.

Access: open the serial tty (serialport lib handles DTR/line-coding). 64-byte
command written to bulk OUT; responses arrive on bulk IN.

## Command map (from a 0x00..0xFF first-byte bitwalk)
Valid command range is **0x00–0x06**; 0x07+ return nothing.
Fixed response sizes (140 ms window):
- 0x00 -> 64 bytes, all zero        (ack / status?)
- 0x01 -> 64 bytes, all zero
- 0x02 -> 128 bytes, all zero
- 0x03 -> 64 bytes, all zero
- **0x04 -> 320 bytes, NON-ZERO**   (<- the data command; likely cart header/info)
- 0x05 -> 60 bytes, all zero
- 0x06 -> 4 bytes, all zero

## CRACKED — ROM dump protocol (working, see dump-rom.js)
- Read command = 64-byte packet: `[0]=0x00`, **`[5]=0x01`** (trigger; a zero
  payload just returns a 64-byte ack). Response = `[64-byte status frame][0x4000
  ROM bank]` = 16448 bytes. ROM data starts at response offset 64 (Nintendo logo
  lands at 64+0x104 = 324).
- It's a **streaming cursor**: each read returns the next 16 KB bank sequentially.
- **On a fresh plug the first read = bank 0.** No software reset found (0x02/04/05/06
  don't rewind; reopening the port doesn't either) — a physical replug is the only
  reset. Excessive probing hangs/de-enumerates the device (replug to recover).
- Dump = strip the 64-byte frame from each chunk, concat; bank count from header
  byte 0x148. `node dump-rom.js` → dumped/<title>.gb (verified: header checksum OK,
  and the dump boots in the gb-core emulator).
- 0x04 = a ~320-byte cart-info/identify block (parsed title etc.); 0x02→128B,
  0x05→60B, 0x06→4B (unmapped: likely save-read / bank-set / status).

## Next steps (on resume, do NOT blind-sweep — it hung the device)
1. Deep-dump 0x04 (320B): look for the cart header — Nintendo logo
   (ce ed 66 66 cc 0d 00 0b 03 73 00 83 ...), title ASCII (0x134), cart type
   (0x147), ROM size (0x148). This tells us MBC + size.
2. Figure out the ROM-read stream command: likely 0x00 (per public notes) needs
   the 63 payload bytes filled (address/length/bank params) OR a longer read
   window — 0x00's 64 zeros may be an ack before a stream that our 140ms window
   missed. Try 0x00 then keep reading for several seconds.
3. Map 0x02/0x05/0x06 (probably: set-bank / read-save / status).
4. AVOID whatever command in 0x00..0x06 caused the de-enumeration — reintroduce
   commands one at a time with a replug budget.
