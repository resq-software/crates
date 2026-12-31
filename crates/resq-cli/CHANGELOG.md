# Changelog

All notable changes to this project will be documented in this file.

## [0.6.2](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.6.2) - 2026-12-31

### Fixed

- *(hooks)* Do not abort on an unset HOME when resq is missing ([#320](https://github.com/resq-software/crates/pull/320))
- *(resq-cli)* Correct the --model default and replace yanked dependencies ([#327](https://github.com/resq-software/crates/pull/327))


## [0.6.1](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.6.1) - 2026-12-25

### Fixed

- Keep protected files in resq-clean, match API keys to providers, scan merge commits ([#324](https://github.com/resq-software/crates/pull/324))


## [0.6.0](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.6.0) - 2026-12-25

### Added

- Make resq docs configurable and rename a resq-flame command ([#321](https://github.com/resq-software/crates/pull/321))

### Fixed

- *(copyright)* Never stamp above a markdown frontmatter fence ([#318](https://github.com/resq-software/crates/pull/318))
- *(copyright)* Never stamp generated files ([#316](https://github.com/resq-software/crates/pull/316))
- *(hooks)* Two real LFS-guard defects and a comment that lies about fail-closed ([#315](https://github.com/resq-software/crates/pull/315))


## [0.5.7](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.5.7) - 2026-12-24

### Fixed

- *(resq-cli)* Hide short secrets in the scan's -v output ([#308](https://github.com/resq-software/crates/pull/308))


## [0.5.6](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.5.6) - 2026-12-23

### Fixed

- *(resq-cli)* Make path::pattern entries in .secretsignore work ([#305](https://github.com/resq-software/crates/pull/305))
- *(resq-cli)* Scan what the commit holds, and fail on history findings ([#302](https://github.com/resq-software/crates/pull/302))
- *(resq-cli)* Stop pre-commit from widening or splitting a commit ([#298](https://github.com/resq-software/crates/pull/298))


## [0.5.5](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.5.5) - 2026-12-23

### Fixed

- *(resq-cli)* Change only the header's own lines in a copyright rewrite ([#304](https://github.com/resq-software/crates/pull/304))
- *(hooks)* Run the local override on every commit path, stop reporting versioning as run ([#299](https://github.com/resq-software/crates/pull/299))


## [0.5.4](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.5.4) - 2026-12-23

### Fixed

- *(audit)* Stop reporting an empty osv-scanner run as a vulnerability ([#295](https://github.com/resq-software/crates/pull/295))


## [0.5.3](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.5.3) - 2026-12-23

### CI

- Enable the private-name guard on this repo ([#264](https://github.com/resq-software/crates/pull/264))

### Fixed

- *(secrets)* Stop flagging gh-aw generated hashes as high-entropy secrets ([#292](https://github.com/resq-software/crates/pull/292))
- *(hooks)* Run git lfs pre-push unconditionally, not behind a probe ([#291](https://github.com/resq-software/crates/pull/291))
- *(hooks)* Name the workspace in lockfile advice, and report RESQ_PRECOMMIT_SKIP ([#289](https://github.com/resq-software/crates/pull/289))
- *(hooks)* Probe for LFS before invoking it in pre-push ([#290](https://github.com/resq-software/crates/pull/290))
- *(hooks)* Run Git LFS from the canonical pre-push ([#288](https://github.com/resq-software/crates/pull/288))
- *(resq-cli)* Make the pre-commit version prompt finish and report failures ([#287](https://github.com/resq-software/crates/pull/287))
- *(hooks)* Give prepare-commit-msg skip control, and stop lying about versioning ([#248](https://github.com/resq-software/crates/pull/248))


## [0.5.2](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.5.2) - 2026-10-02



## [0.5.1](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.5.1) - 2026-10-02

### Fixed

- *(copyright)* Stop licence prose and sentence periods becoming the author ([#239](https://github.com/resq-software/crates/pull/239))

### Miscellaneous

- *(resq-cli)* Release v0.5.1 ([#240](https://github.com/resq-software/crates/pull/240))



## [0.5.1](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.5.1) - 2026-10-02

### Fixed

- *(copyright)* Stop licence prose and sentence periods becoming the author ([#239](https://github.com/resq-software/crates/pull/239))



## [0.5.0](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.5.0) - 2026-10-01

### Fixed

- *(copyright)* Find headers anywhere, and never silently relicense ([#236](https://github.com/resq-software/crates/pull/236))

### Miscellaneous

- *(compliance)* Release SBOMs and provenance, security policy, SPDX headers ([#229](https://github.com/resq-software/crates/pull/229))



## [0.4.7](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.4.7) - 2026-09-22

### Fixed

- *(changelog)* Stop the release loop by matching cliff's header ([#226](https://github.com/resq-software/crates/pull/226))



## [0.4.6](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.4.6) - 2026-09-22

## [0.4.5](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.4.5) - 2026-09-22

## [0.4.4](https://github.com/resq-software/crates/releases/tag/resq-cli-v0.4.4) - 2026-09-22

## [0.4.3](https://github.com/resq-software/crates/releases/tag/0.4.3) - 2026-09-21

### Added

- *(hooks)* Make GIT_HOOKS_SKIP granular and fail-closed ([#206](https://github.com/resq-software/crates/pull/206))

### Testing

- *(cli)* Guard the parser, and fix the `resq commit` verbose collision ([#208](https://github.com/resq-software/crates/pull/208))

## [0.4.3](https://github.com/resq-software/crates/releases/tag/0.4.3) - 2026-09-21

### Added

- *(hooks)* Make GIT_HOOKS_SKIP granular and fail-closed ([#206](https://github.com/resq-software/crates/pull/206))

### Testing

- *(cli)* Guard the parser, and fix the `resq commit` verbose collision ([#208](https://github.com/resq-software/crates/pull/208))

## [0.4.2](https://github.com/resq-software/crates/releases/tag/0.4.2) - 2026-09-07

## [0.4.1](https://github.com/resq-software/crates/releases/tag/0.4.1) - 2026-08-31

### Fixed

- Resolve failing CI (run 32567831345) ([#186](https://github.com/resq-software/crates/pull/186))

## [0.4.1](https://github.com/resq-software/crates/releases/tag/0.4.1) - 2026-08-24

## [0.4.0](https://github.com/resq-software/crates/releases/tag/0.4.0) - 2026-08-17

### Fixed

- *(secrets)* Stop flagging SHA-pinned Action refs as high-entropy secrets ([#171](https://github.com/resq-software/crates/pull/171))
- *(hooks)* Stop copyright rewriting canonical hooks, and fix four template defects ([#170](https://github.com/resq-software/crates/pull/170))
- *(pre-commit)* Scope the copyright step to staged files, and unbreak copyright/secrets ([#169](https://github.com/resq-software/crates/pull/169))

### Miscellaneous

- Remove resq-deploy, resq-health, resq-logs crates ([#139](https://github.com/resq-software/crates/pull/139))

## [0.4.0](https://github.com/resq-software/crates/releases/tag/0.4.0) - 2026-08-10

### Miscellaneous

- Remove resq-deploy, resq-health, resq-logs crates ([#139](https://github.com/resq-software/crates/pull/139))

## [0.3.2](https://github.com/resq-software/crates/releases/tag/0.3.2) - 2026-07-06

## [0.3.1](https://github.com/resq-software/crates/releases/tag/0.3.1) - 2026-06-08

### Dependencies

- *(deps)* Update shlex requirement from 1.3 to 2.0 ([#98](https://github.com/resq-software/crates/pull/98))

## [0.3.1](https://github.com/resq-software/crates/releases/tag/0.3.1) - 2026-06-01

### Dependencies

- *(deps)* Update shlex requirement from 1.3 to 2.0 ([#98](https://github.com/resq-software/crates/pull/98))

## [0.3.0](https://github.com/resq-software/crates/releases/tag/0.3.0) - 2026-05-11

### Added

- *(cli)* Scan/tui command groups (Stage 3) ([#75](https://github.com/resq-software/crates/pull/75))
- *(cli)* Global flags + shell completions + richer help (Stage 1) ([#74](https://github.com/resq-software/crates/pull/74))
- Add resq commit with multi-provider AI commit message generation ([#70](https://github.com/resq-software/crates/pull/70))
- *(cli)* Extract `resq format` subcommand from pre_commit orchestrator ([#62](https://github.com/resq-software/crates/pull/62))
- *(cli)* Consolidate hook surface under `hooks`; deprecate `dev` paths ([#60](https://github.com/resq-software/crates/pull/60))
- *(copyright)* Detect author mismatch, not just license mismatch ([#59](https://github.com/resq-software/crates/pull/59))

### CI

- Migrate to reusable rust-ci, remove clippy.yml + deny.yml ([#71](https://github.com/resq-software/crates/pull/71))

### Changed

- *(cli)* Remove orphaned lqip / cost / tree-shake commands ([#61](https://github.com/resq-software/crates/pull/61))

## [0.3.0](https://github.com/resq-software/crates/releases/tag/0.3.0) - 2026-05-04

### Added

- *(cli)* Scan/tui command groups (Stage 3) ([#75](https://github.com/resq-software/crates/pull/75))
- *(cli)* Global flags + shell completions + richer help (Stage 1) ([#74](https://github.com/resq-software/crates/pull/74))
- Add resq commit with multi-provider AI commit message generation ([#70](https://github.com/resq-software/crates/pull/70))
- *(cli)* Extract `resq format` subcommand from pre_commit orchestrator ([#62](https://github.com/resq-software/crates/pull/62))
- *(cli)* Consolidate hook surface under `hooks`; deprecate `dev` paths ([#60](https://github.com/resq-software/crates/pull/60))
- *(copyright)* Detect author mismatch, not just license mismatch ([#59](https://github.com/resq-software/crates/pull/59))

### CI

- Migrate to reusable rust-ci, remove clippy.yml + deny.yml ([#71](https://github.com/resq-software/crates/pull/71))

### Changed

- *(cli)* Remove orphaned lqip / cost / tree-shake commands ([#61](https://github.com/resq-software/crates/pull/61))

## [0.2.6](https://github.com/resq-software/crates/releases/tag/0.2.6) - 2026-04-14

## [0.2.5](https://github.com/resq-software/crates/releases/tag/0.2.5) - 2026-04-14

### Added

- *(resq-cli)* `hooks` subcommand + `dev scaffold-local-hook` ([#48](https://github.com/resq-software/crates/pull/48))
- *(resq-cli)* Scaffold hooks from embedded templates + release workflow ([#46](https://github.com/resq-software/crates/pull/46))
- Add comprehensive examples directory with runnable demos ([#38](https://github.com/resq-software/crates/pull/38))

### Changed

- Rename crate directories to match package names, fix stale references, and add comprehensive docs

### Testing

- *(resq-cli)* Integration tests + fix install-hooks partial-layout bug ([#49](https://github.com/resq-software/crates/pull/49))

## [0.2.5](https://github.com/resq-software/crates/releases/tag/0.2.5) - 2026-04-13

### Added

- Add comprehensive examples directory with runnable demos ([#38](https://github.com/resq-software/crates/pull/38))

### Changed

- Rename crate directories to match package names, fix stale references, and add comprehensive docs

## [0.2.4](https://github.com/resq-software/crates/compare/resq-cli-v0.2.3...resq-cli-v0.2.4) - 2026-04-08

### Other

- apply PR review feedback — glob members, fix deploy-cli broken links, sync CLAUDE.md ([#36](https://github.com/resq-software/crates/pull/36))

## [0.2.3](https://github.com/resq-software/crates/compare/resq-cli-v0.2.2...resq-cli-v0.2.3) - 2026-03-27

### Other

- update repo references after rename cli → crates

## [0.2.2](https://github.com/resq-software/crates/compare/resq-cli-v0.2.1...resq-cli-v0.2.2) - 2026-03-17

### Other

- address cli review follow-ups
- optimize rust workspace configuration
- remove gitleaks binary and update configuration files

## [0.2.1](https://github.com/resq-software/crates/compare/resq-cli-v0.2.0...resq-cli-v0.2.1) - 2026-03-15
## [0.2.1](https://github.com/resq-software/crates/compare/resq-cli-v0.2.0...resq-cli-v0.2.1) - 2026-03-15

### Fixed

- *(ci)* replace gitleaks-action with free CLI binary — org license not configured
<!--
  Copyright 2026 ResQ

  Licensed under the Apache License, Version 2.0 (the "License");
  you may not use this file except in compliance with the License.
  You may obtain a copy of the License at

      http://www.apache.org/licenses/LICENSE-2.0

  Unless required by applicable law or agreed to in writing, software
  distributed under the License is distributed on an "AS IS" BASIS,
  WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
  See the License for the specific language governing permissions and
  limitations under the License.
-->

## [0.2.0](https://github.com/resq-software/crates/compare/resq-cli-v0.1.0...resq-cli-v0.2.0) - 2026-03-15

### Other

- add dev tooling — hooks, skills, agents, codecov, dependabot
