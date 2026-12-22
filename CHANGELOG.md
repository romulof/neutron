# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html)
via [Conventional Commits](https://www.conventionalcommits.org/).

## [2.1.1](https://github.com/romulof/neutron/compare/v2.1.0...v2.1.1) (2026-12-22)


### Bug Fixes

* **manager:** add symbolic atom window icon and polish sidebar ([71b4c5f](https://github.com/romulof/neutron/commit/71b4c5f9470fdef15f6ff39522e2ef9255bb0756))

## [2.1.0](https://github.com/romulof/neutron/compare/v2.0.0...v2.1.0) (2026-12-02)


### Features

* **dlss:** support NGX updater, Streamline upgrade, and MFG ([db74aad](https://github.com/romulof/neutron/commit/db74aadd73c6a904e6e95d26f12e5efd68c4070b)), closes [#4](https://github.com/romulof/neutron/issues/4)

## [2.0.0](https://github.com/romulof/neutron/compare/v1.0.0...v2.0.0) (2026-12-02)


### ⚠ BREAKING CHANGES

* Wrapper persistence now uses NEUTRON_WRAPPERS and NEUTRON_WRAPPER_<NAME> instead of NEUTRON_WRAPPER_ORDER, MANGOHUD, NEUTRON_USE_GAMEMODE, NEUTRON_USE_GAMESCOPE, NEUTRON_DISABLE_SMT, and NEUTRON_CUSTOM_WRAPPER_*.

### Features

* **install:** add one-liner installer script and latest release tag automation ([1188853](https://github.com/romulof/neutron/commit/11888537e399d379f49711136fc25da07c105378))
* **manager:** show all effective envvars in table, support overrides, and wrap mangohud ([d1a1508](https://github.com/romulof/neutron/commit/d1a1508822285ee51f08115cbeaea325f73a8dc0))
* unify wrapper config format and game override UX ([8768f48](https://github.com/romulof/neutron/commit/8768f4885051f42d358431099c2721b2624d53df))
* **wrappers:** overhaul wrapper management, ordering, and override UI ([da43e73](https://github.com/romulof/neutron/commit/da43e73bce13c8e3e6a79cb9784fd96b2bb3b7c7))

## [1.0.0] - 2026-11-22

### Features

- **manager:** Standalone GTK4 / Libadwaita settings manager for `global.env` and per-game Steam Proton overrides (`~/.config/neutron/*.env`).
- **managed:** Built-in toggles and editors for Proton version, launcher timeout, GameMode, MangoHud, GameScope, SMT disabling, VRAM headroom reservation, shader cache size, and DLSS presets.
- **launcher:** Pre-launch countdown window (`waitforexitandrun` and `launch %command%`) with F2 quick-configure, immediate launch, and cancel actions.
- **packaging:** Arch Linux / AUR `PKGBUILD` definitions, `Makefile` installation targets, and standalone `x86_64` AppImage packaging.
