# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.8](https://github.com/isama92/isanager/compare/v0.1.7...v0.1.8) - 2026-12-18

### Added

- rebuild locally built images on update (build: true) ([#45](https://github.com/isama92/isanager/pull/45))

### Other

- *(deps)* bump the actions-minor-patch group across 1 directory with 2 updates ([#43](https://github.com/isama92/isanager/pull/43))
- *(deps)* bump the cargo-minor-patch group across 1 directory with 2 updates ([#44](https://github.com/isama92/isanager/pull/44))
- coverage gate at 98% lines, CI job renamed to match ([#40](https://github.com/isama92/isanager/pull/40))
- raise coverage to 99.25% and the gate to 99% lines ([#39](https://github.com/isama92/isanager/pull/39))

## [0.1.7](https://github.com/isama92/isanager/compare/v0.1.6...v0.1.7) - 2026-11-29

### Added

- suspend and resume to restart only the services that were running ([#37](https://github.com/isama92/isanager/pull/37))

## [0.1.6](https://github.com/isama92/isanager/compare/v0.1.5...v0.1.6) - 2026-11-29

### Added

- disabled services, and check-disabled to find the ones still running ([#35](https://github.com/isama92/isanager/pull/35))

## [0.1.5](https://github.com/isama92/isanager/compare/v0.1.4...v0.1.5) - 2026-11-29

### Added

- self-update command installs the latest release ([#33](https://github.com/isama92/isanager/pull/33))

## [0.1.4](https://github.com/isama92/isanager/compare/v0.1.3...v0.1.4) - 2026-11-28

### Added

- service priority orders up, down, update and recreate ([#31](https://github.com/isama92/isanager/pull/31))

## [0.1.3](https://github.com/isama92/isanager/compare/v0.1.2...v0.1.3) - 2026-11-28

### Added

- config_file setting to load the service list from any path ([#29](https://github.com/isama92/isanager/pull/29))

## [0.1.2](https://github.com/isama92/isanager/compare/v0.1.1...v0.1.2) - 2026-11-28

### Added

- base_dir for relative service paths and $VAR expansion ([#27](https://github.com/isama92/isanager/pull/27))

### Other

- only feat and fix commits open a release PR ([#26](https://github.com/isama92/isanager/pull/26))

## [0.1.1](https://github.com/isama92/isanager/compare/v0.1.0...v0.1.1) - 2026-11-28

### Other

- remove the migration inventory, move decisions to docs/ ([#25](https://github.com/isama92/isanager/pull/25))
- release v0.1.0 ([#23](https://github.com/isama92/isanager/pull/23))

## [0.1.0](https://github.com/isama92/isanager/releases/tag/v0.1.0) - 2026-11-28

### Other

- enable release-plz and the release workflow ([#21](https://github.com/isama92/isanager/pull/21))
- post rename cleanup of the Claude setup and isanager-v2 links ([#20](https://github.com/isama92/isanager/pull/20))
- Part 12: packaging, docs and repo hygiene ([#19](https://github.com/isama92/isanager/pull/19))
- Part 11: entry point, dispatch and exit codes ([#18](https://github.com/isama92/isanager/pull/18))
- Part 10d: table rendering, colours, NO_COLOR and broken pipe ([#17](https://github.com/isama92/isanager/pull/17))
- Part 10c: summary rules ([#16](https://github.com/isama92/isanager/pull/16))
- Part 10b: ps JSON parsing ([#15](https://github.com/isama92/isanager/pull/15))
- Part 10a: status collection ([#14](https://github.com/isama92/isanager/pull/14))
- Part 9: logs with optional -f ([#13](https://github.com/isama92/isanager/pull/13))
- Part 8: up, down, recreate and update ([#12](https://github.com/isama92/isanager/pull/12))
- Part 7b: attached execution ([#11](https://github.com/isama92/isanager/pull/11))
- Give docker no stdin in captured execution (D23) ([#10](https://github.com/isama92/isanager/pull/10))
- Part 7a: captured execution with merged streams ([#9](https://github.com/isama92/isanager/pull/9))
- Part 6: ${VAR} expansion in service paths ([#8](https://github.com/isama92/isanager/pull/8))
- Part 5: target resolution ([#7](https://github.com/isama92/isanager/pull/7))
- Part 4: validation of the command line against config.yaml ([#6](https://github.com/isama92/isanager/pull/6))
- Part 3: config.yaml loading and service model ([#5](https://github.com/isama92/isanager/pull/5))
- Part 2: isanager.ini settings and stderr logging ([#4](https://github.com/isama92/isanager/pull/4))
- Part 1: CLI parsing ([#3](https://github.com/isama92/isanager/pull/3))
- Add CodeRabbit as second reviewer ([#2](https://github.com/isama92/isanager/pull/2))
- Project setup: toolchain, quality gate, coverage, CI, decisions ([#1](https://github.com/isama92/isanager/pull/1))
- init rust
- claude settings, gitignore, gitattr
- Add LICENSE
- first commit
