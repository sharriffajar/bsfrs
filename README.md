# bsfrs

Clean-room, zero-dependency pure-Rust Bitstream Filter engine (`hw-bsf` target).

## Features

- **`h264_mp4toannexb`**: Converts length-prefixed AVCC packets plus `avcC` extradata to Annex-B (`00 00 00 01` start codes), injecting SPS/PPS before IDR frames and handling 1/2/4-byte `lengthSizeMinusOne`, multiple SPS/PPS, and AUD ordering.
- **`h264_annexbtomp4`**: Converts Annex-B streams to length-prefixed AVCC and builds `avcC` extradata.
- **`hevc_mp4toannexb`**: Converts length-prefixed HVCC packets plus `hvcC` extradata to Annex-B, injecting parameter set arrays (VPS/SPS/PPS/SEI prefix in record order) before IRAP frames and handling 1/2/4-byte length sizes.
- **`aac_adtstoasc` / `aac_asctoadts`**: Strips 7- or 9-byte (CRC) ADTS headers to produce `AudioSpecificConfig` + raw AAC payloads, and synthesizes 7-byte ADTS headers from ASC.
- **Unit inspection & filtering**: Inspect and keep/drop NAL units for H.264 and HEVC, plus AV1 OBU header parsing (with LEB128 size decoding) and filtering.
- **Hardening**: `#![forbid(unsafe_code)]` in `bsfrs-core` and `bsfrs`, bounded allocations, checked arithmetic, and 25,000 randomized malformed fuzz iterations with 0 panics and 0 hangs.

## Workspace Layout

| Crate | Purpose |
| --- | --- |
| `crates/bsfrs-core` | `#![forbid(unsafe_code)]`, zero external crates, core BSF engine |
| `crates/bsfrs` | `#![forbid(unsafe_code)]`, safe Rust facade and CLI |
| `crates/bsfrs-capi` | `cdylib` (`libbsfrs.so.0`, 11 locked `bsfrs_*` symbols, `catch_unwind` + null guards) |
| `crates/bsfrs-diff-test` | Real-corpus parity against local FFmpeg 6.1.1 + throughput benchmarks |
| `crates/bsfrs-web` | Minimal `wasm32-unknown-unknown` WASM bindings (`web/bsfrs_web.wasm`, 57 KiB) |

## Verification & Parity (FFmpeg 6.1.1)

Measured via `cargo run --release -p bsfrs-diff-test` on Linux x86_64:

| Filter | Result | Details |
| --- | --- | --- |
| `h264_mp4toannexb` | PASS | 50 samples, 59 NALs, 4 IDR, 100% NAL payload match (bsfrs emits uniform 4-byte start codes; FFmpeg emits 3-byte for non-leading NALs in the same AU) |
| `hevc_mp4toannexb` | PASS | 50 samples, 66 NALs, 4 IRAP, 100% NAL payload match, `exact_bytes=true` |
| `aac_adtstoasc` / `asctoadts` | PASS | 88 frames, `ASC=[12, 08]`, 100% roundtrip match |

## Throughput Benchmarks (Release)

| Operation | Throughput |
| --- | --- |
| `h264_mp4toannexb` | 3,984.0 MiB/s |
| `hevc_mp4toannexb` | 3,472.6 MiB/s |
| `aac_adtstoasc` | 3,941.2 MiB/s |
| `filter_h264` | 574.5 MiB/s |

## Scope Notes

- `h264_mp4toannexb` uses 4-byte `00 00 00 01` start codes uniformly (always valid Annex-B; differs from FFmpeg's 3-byte `00 00 01` optimization on trailing NALs in the same access unit).
- `av1` covers OBU header parsing and keep/drop filtering rather than full AV1 re-encoding or frame reordering.
- `bsfrs-capi` builds `cdylib` only (`libbsfrs.so.0`) to avoid `rlib` filename collisions with the `bsfrs` crate.

## Build & Test

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
cargo run --release -p bsfrs-diff-test
cargo build -p bsfrs-web --target wasm32-unknown-unknown --release
```

## License

Dual-licensed under `MIT OR Apache-2.0`.
