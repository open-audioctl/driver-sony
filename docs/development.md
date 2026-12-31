# Development, CLI & Advanced Configuration

## Building from Source

From this repository, with sibling `contract/` and `driver-common/` repositories, configure the local SDK and build on Linux. Install the development packages for D-Bus, libudev, and OpenSSL, plus `pkg-config`.

```bash
../contract/scripts/export-sdk.sh --dev-config .
cargo build --locked --workspace
```

With the driver installed and the device connected, use the session daemon through `open-audioctl`:

```bash
open-audioctl refresh --json
open-audioctl list --json
open-audioctl show DEVICE_ID --json
open-audioctl mode-dry-run sony ambient 15 --json
```

Replace `DEVICE_ID` with the ID from `list`.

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
