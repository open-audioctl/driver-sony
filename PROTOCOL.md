# Sony MDR v2 & Airoha FOTA Wire Protocol (`open-audioctl-sony`)

Clean-room specification of the wire protocols implemented in `open-audioctl-sony` for Sony WH-1000XM6.

## Device Matching

- Discovery manifest (`manifest.toml`) requires a Bluetooth candidate matching Sony MDR service UUIDs (`96cc203e-5068-46ad-b32d-e316f5e069ba` or `956c7b26-d49a-4ba8-b03f-b17d393cb6e2`), name prefix (`WH-1000XM6` or `LE_WH-1000XM6`), and Sony hardware modalias prefix (`bluetooth:v054Cp` or `usb:v054Cp`).
- `models::wh1000xm6::matches_device` rejects disconnected or blocked devices, alias-only renames, missing/non-Sony modaliases, and hardware PID vs. model-name conflicts.

## Transport & Framing (Tandem / MDR v2)

- **Transport:** Bluetooth Classic RFCOMM, channel `9` (`SONY_RFCOMM_CHANNEL`), with a single 350 ms retry via `Clock::sleep` on transient `EBUSY`.
- **Envelope:** `0x3E` (`FRAME_START`) + escaped `[kind, seq, len_be32, payload..., checksum]` + `0x3C` (`FRAME_END`).
- **Escaping:** `0x3C` -> `0x3D 0x2C`, `0x3D` -> `0x3D 0x2D`, `0x3E` -> `0x3D 0x2E`.
- **Checksum:** Wrapping 8-bit sum over unescaped `[kind, seq, len_be32, payload...]`.
- **Data types:** `0x01` ACK, `0x0C` Table 1 MDR, `0x0E` Table 2 MDR, `0x1C` / `0x1E` one-shot frames.
- **Sequencing:** Alternating 1-bit `seq` (`0`/`1`); ACK carries `1 - seq`. Session waits for both ACK and matching response under a single 5 s deadline and closes on EOF, I/O error, or timeout without retrying ambiguous writes.

## Legacy Dry-Run (`0x17`) vs. Live NC/ASM (`0x19`)

- **Offline `mode-dry-run` (legacy `0x17`, `safe_to_write = false`):**
  - `anc`: `68 17 01 01 00 00 00`
  - `ambient 20`: `68 17 01 01 01 00 14`
  - `off`: `68 17 01 00 00 00 00`
  - Ambient levels outside `1..=20` and unknown models are rejected before any transport code runs.
- **Live WH-1000XM6 control (`0x19`):**
  - Status (`0x62 0x19` -> `0x63 0x19 <enable>`), Read (`0x66 0x19` -> 9-byte `0x67 0x19 ...`), Write (`0x68 0x19 ...` -> 9-byte `0x69 0x19 ...`).
  - Standalone `RET_PARAM` with `on_off = 0, mode = 0` is treated as ambiguous between ANC and Off unless confirmed earlier in the same continuous session.

## Feature Modules

| Section | MDR Table | Opcodes / Function IDs | Notes |
|---|---|---|---|
| `noise` | Table 1 | `0x62..=0x69` (`0x19`, `0x30`), `FN 0x6D / 0x69` | NC/ASM + NC/AMB button cycle |
| `eq` | Table 1 | `0x50..=0x5B` (`0x04`), `FN 0x57` | Preset selection (`nbands = 0`) + editable user slots `0xA0..=0xA5` with opaque revision check + Clear Bass (`0x10`) |
| `sound` | Table 1 / 2 | `0xE2..=0xE9` (`0x01`, `0x04`, `0x09`), `0xA6/0xA7`, `FN T2 0x54` | DSEE Extreme, BGM Mode + room size, 360 Upmix, read-only volumes, Safe Listening presence |
| `controls` | Table 1 / 2 | `0xF0..=0xF9` (`0x01`, `0x0C`, `0x0F`, T2 `0x0B`), `0xD0..=0xD9` | Speak-to-Chat, pause on removal, head gestures, mic controls, touch panel, sidetone |
| `power` | Table 1 | `0x20..=0x29` (`0x00`, `0x05`), `0xE2..=0xE9` (`0x05`), `0xD0..=0xD9` | Battery, auto power off, confirm-gated connection mode & multipoint |
| `voice` | Table 2 | `0x40..=0x49` (`0x01`, `0x20`), `FN T2 0x42` | Toggle, installed languages (CJK with English labels), volume `-2..=2` |
| `firmware` | Table 1 + Airoha RACE | `0x04/0x05`, `0x30..=0x37`, SPP `8901dfa8-5c7e-4d8f-9f0c-c2b70683f5f0` | Sony Automagic (`ENC0001..3`, `HAS0001..3`) + `open-audioctl-airoha` Single FOTA (`MT2855` -> 2 pages/pkt) |
