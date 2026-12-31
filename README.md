<p align="center">
  <img src="docs/assets/logo.svg" alt="open-audioctl/driver-sony" width="640">
</p>

[![CI](https://github.com/open-audioctl/driver-sony/actions/workflows/ci.yml/badge.svg)](https://github.com/open-audioctl/driver-sony/actions/workflows/ci.yml)
[![License: MITNC-1.1](https://img.shields.io/badge/License-MITNC--1.1-blue.svg)](LICENSE)
[![Contract](https://img.shields.io/badge/Contract-v1.0-0ea5e9.svg)](https://github.com/open-audioctl/contract)
[![MSRV](https://img.shields.io/badge/MSRV-1.100.1-orange.svg)](rust-toolchain.toml)

`open-audioctl` driver for Sony audio devices, with a portable MDR v2 and Airoha firmware protocol library in `protocol/`.

> [!WARNING]
> **Firmware Update Disclaimer**: Firmware flashing is experimental and provided **strictly at your own risk**. The authors and contributors are **not responsible for bricked, corrupted, or otherwise damaged hardware**. Whenever possible, we strongly recommend updating firmware using the official **Sony Sound Connect** app.

## Quick Start

### Arch Linux (AUR)

```bash
yay -S open-audioctl-driver-sony
```

This pulls in `open-audioctl` automatically, installs the driver binary and `/usr/share/open-audioctl/drivers/sony.toml`, and makes it available to `open-audioctld` immediately.

### Ubuntu / Debian (`.deb`)

Download the `.deb` package for Ubuntu 24.04+ / Debian 13+ from [GitHub Releases](https://github.com/open-audioctl/driver-sony/releases/latest) (requires `open-audioctl`):

```bash
curl -fLO https://github.com/open-audioctl/daemon/releases/download/v1.1.2/open-audioctl_1.1.2-1_amd64.deb
curl -fLO https://github.com/open-audioctl/driver-sony/releases/download/v1.1.2/open-audioctl-driver-sony_1.1.2-1_amd64.deb
sudo apt install ./open-audioctl_1.1.2-1_amd64.deb ./open-audioctl-driver-sony_1.1.2-1_amd64.deb
```

### Building from source

From this repository, with sibling `contract/` and `driver-common/` repositories, configure the local SDK and build on Linux. Install the development packages for D-Bus, libudev, and OpenSSL, plus `pkg-config`.

```bash
../contract/scripts/export-sdk.sh --dev-config .
cargo build --locked --workspace
```

With the driver installed and the device connected, use the session daemon through `open-audioctl`.

```bash
open-audioctl refresh --json
open-audioctl list --json
open-audioctl show DEVICE_ID --json
open-audioctl mode-dry-run sony ambient 15 --json
```

Replace `DEVICE_ID` with the ID from `list`.

## Supported Models

| Model | Connection | Features |
|---|---|---|
| Sony WH-1000XM6 (`wh-1000xm6`) | Bluetooth Classic (MDR v2) | Battery, ANC and ambient sound (levels 1–20), 10-band EQ with Clear Bass, DSEE Extreme, BGM Mode, 360 Upmix, Speak-to-Chat, wearing detection, gesture and microphone settings, multipoint, voice guidance, and firmware checks and updates |

## CLI & Fixture Mode

The daemon starts `open-audioctl-driver-sony` directly. Use `--fixture-dir DIR` for a simulated headset with no Bluetooth or network access, `models --json` to list models offline, or `--help` for all options.

`mode-dry-run [MODEL] <anc|ambient LEVEL|off> --json` prints legacy command bytes for inspection only. It never connects to the headset. Ambient levels range from 1 to 20.

## Proxy Configuration

Set the proxy in the KDE Plasma widget for firmware checks and downloads. When running the driver directly, `--proxy URL` takes priority over `OPEN_AUDIOCTL_PROXY`, then `HTTPS_PROXY`, `https_proxy`, `ALL_PROXY`, and `all_proxy`. Supported schemes are HTTP, HTTPS, SOCKS5, and SOCKS5h.

## Optional Local Artwork

Save a PNG up to 2 MiB at `~/.local/share/open-audioctl/assets/sony/wh-1000xm6.png`. If you set `XDG_DATA_HOME`, use that directory in place of `~/.local/share`. The widget uses the standard headphones icon by default.

## Verification

```bash
cargo fmt --all -- --check
cargo test --locked --workspace --all-features
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo tree -p open-audioctl-sony -e normal
bash -n packaging/PKGBUILD && (cd packaging && makepkg --printsrcinfo)
```

## License

This project is licensed under MITNC-1.1 (`LicenseRef-MITNC-1.1`). See [LICENSE](LICENSE).
