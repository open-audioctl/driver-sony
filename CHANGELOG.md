# Changelog

This project follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and uses [Semantic Versioning](https://semver.org/).

## [1.2.0] - 2027-01-01

### Changed
- Recognize WH-1000XM6 devices with the Sony name prefix and verified Bluetooth device IDs. Reject conflicting names or incomplete device information.

## [1.1.2] - 2026-12-31

### Fixed
- `Cargo.lock` SDK patch entries for `--locked` CI and `.deb` release builds.

## [1.1.1] - 2026-12-31

### Fixed
- Formatting (`rustfmt`) and release version metadata (`Cargo.toml`, `PKGBUILD`, `CHANGELOG.md`).

## [1.1.0] - 2026-12-31

### Added
- 15-language embedded localization catalogs (`en`, `ru`, `zh-CN`, `zh-TW`, `ja`, `ko`, `ar`, `es`, `fr`, `de`, `pt`, `it`, `tr`, `pl`, `uk`).

## [1.0.0] - 2026-12-31

### Added

- WH-1000XM6 controls over Bluetooth Classic, including noise control and equalizer.
- Firmware check and single-device update support, plus an offline legacy mode dry-run.
