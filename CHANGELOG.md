# Changelog

All notable changes to `controlexpert-com-mcp` are documented in this file.

## [Unreleased]

## [1.2.0] - 2026-12-30

Upgrade recommended: 1.1.0 could call two different programs identical, and could break a project when renaming a variable used by an SFC transition.

### Check when upgrading
- `ce_xef_diff` returns a different result: read `summary.verdict`.
- `ce_project_analyze` answers a project that has errors with `ok: false` and its `messages`, instead of failing the call.
- Building while connected to a PLC also needs `CE_MCP_ALLOW_PLC_WRITE=1`, and the simulator must be on this computer unless `CE_MCP_ALLOW_PLC_CONNECTION=1`.

### Fixed
- **`ce_xef_diff` no longer calls different programs identical (`src/xef/parts.rs`, `diff.rs`)**: it compared a summary that lacked the Ladder wiring, the order and conditions of the sections, the forced execution order, the task settings and the values of structure elements. It now compares the file itself, and what it does not recognise counts as logic. `summary.verdict` is `identical`, `same_logic`, `order_may_change` or `different_logic`; comments, drawing, configuration, screens and functional modules are listed apart. The export of an unchanged project from Control Expert is `same_logic`.
- **SFC charts are part of the logic (`src/xef/parse.rs`, `xref.rs`, `edit.rs`)**: transitions, step actions, action times, step supervision times and jumps are modelled. Their variables count as used, an undeclared one is reported as `CE2005`, and rename and delete take them into account. Before, renaming a transition variable wrote a broken project and reported success.
- **Rename and delete reach every reference**: section activation conditions, element aliases, the Device DDT of a module and `execAfter` are renamed too, and a variable that is only an alias or a Device DDT can no longer be deleted by accident.
- **Sections in a missing task**: adding one is now an error that lists the existing tasks, instead of a section that never runs. New sections continue the `SectionOrder` of the task.
- **Names over 32 characters** are rejected in edits and reported as `CE1001`/`CE1002`.
- **Shortened answers keep their counters (`src/tools/mod.rs`)**: when an answer exceeds the size limit only lists are cut, at any depth, and `truncated_lists` says how many items each kept and had.
- **Operator screens written by Control Expert are placed (`parse.rs`, `render.rs`)**: `(top,left,bottom,right)` descriptions are read, and the result tells how many objects could not be drawn. Colours and animations are still not reproduced.
- **`ce_project_export_xef` writes `.ZEF` too**: an M580 project cannot be exported to `.XEF`, so the tool never worked with one.
- **`ce_project_analyze` works on its own**: it took the project for reading, which Control Expert refuses to analyze, so it always failed unless a write-access handle was passed.
- **`ce_xef_st_lint` and `ce_xef_validate` give the same verdict (`src/xef/st_scope.rs`)**: the first reported SFC steps as undeclared variables and skipped the code of SFC actions and transitions.
- **Every error code is documented (`src/error.rs`)**: 21 codes were in use without appearing in `ce://guide/codes` or giving a hint. An error can now only be built from the documented list.
- **`ce://guide/codes` matches the validator**: both use one table (`DIAGNOSTIC_CODES`).
- **Project ownership in the simulator check (`src/runtime/windows.rs`)**: a project is traced to the application it came from, so a verified simulator transfer no longer depends on how the reference was obtained.

### Security
- Dependencies with published advisories are updated: `zip` 2 to 9.10, `serde_json` and `tokio`. None of the affected `zip` functions (extracting to disk, encrypted entries) was in use.
- Building while the application is connected to a PLC changes that PLC: it now also needs `CE_MCP_ALLOW_PLC_WRITE=1`.
- Without `CE_MCP_ALLOW_PLC_CONNECTION=1` the simulator must be on this computer (loopback address, `TCPIP` driver). Writes always check it.

### Changed
- **One table of the places that name a variable (`src/xef/references.rs`)**: rename, delete, cross-references and the rename preview share it, and a test runs all of them on every place. The preview also lists the module that owns a Device DDT.
- **One reader of operator screens and of file encodings (`src/xef/screen.rs`)**: replacing screens in Control Expert and querying or drawing them start from the same parsed content. An `.XFM` with a UTF-8 mark and invalid UTF-8 is now rejected instead of guessed.
- **Layers (`src/session.rs`, `files.rs`, `page.rs`, `xef/xml.rs`)**: the workflows over Control Expert work with a `ComSession` instead of the whole server, and the file engine no longer uses the tool layer. All files are written the same way: staged, synced and replaced in one step, never through a link.
- **RMCP SDK**: upgraded to `rmcp 3.17.1` (eight fewer dependencies). A handler that panics is now answered with an error, and buffers of large stdio messages are released.

### Added
- **`ce_project_check` (`src/check.rs`)**: validates a `.ZEF`/`.XEF`, imports it in a Control Expert session of its own, analyzes, builds, exports it again and compares the export with the file. It tells what failed and what Control Expert dropped without an error. It never connects to a PLC or the simulator.
- **Messages of Control Expert (`src/messages.rs`)**: `ce_project_analyze` and `ce_project_check` return errors and warnings with their section, line, column and code, in any language of the editor. A project with errors is now a result (`ok: false`), not a failed call.
- **Pins of FBD and LD blocks (`src/xef/pins.rs`)**: `CE2020` reports a pin or wire the block does not have, on any side, in sections, SFC parts and DFBs. Control Expert drops such a pin, or the whole section when a wire ends on it, and still analyzes with 0 errors when only the pin is lost. `CE2021` says which block types could not be checked because the file does not define them.
- Library blocks defined in the file are known types and functions, so they no longer raise `CE1020` and `CE2005` warnings.
- `ce_xef_validate` accepts `severity`, `offset` and `limit`, and lists errors first.

## [1.1.0] - 2026-12-01

Comprehensive security, resilience, data-integrity, performance, LLM-ergonomics, and multi-version hardening release (197 passing tests, 0 Clippy warnings, smaller release binary with 15 fewer transitive crates).

### Security & Write Safety
- **Unified `PathPolicy` (`src/config.rs`, `src/tools/*`, `src/project_ops.rs`)**: centralized path normalization (including `\\?\UNC\`, `\\?\C:\`, lexical `..`, ancestor canonicalization, Windows Unicode case-insensitive matching, symlink/reparse-point rejection, extension allowlists, and `overwrite: false` default) enforced across every writer — including `ce_xef_batch`, `ce_xef_doc_export`, `ce_xef_variables_csv`, `ce_screens_render`, `ce_screens_export`/`import`, `ce_project_export_xef`, in-place `ce_project_save` (via `ProjectFileName`), and path-taking parameters in `ce_api_call`.
- **Read-only mode & allow-roots**: added `--read-only` / `CE_MCP_READ_ONLY=1` (hides and blocks all mutating tools and file exports), `--allow-root <dir>` / `CE_MCP_ALLOW_ROOTS`, `CE_MCP_PROTECT` env var support, `=`-form CLI parsing, and automatic protection of the dynamically discovered Control Expert install dir and `%CommonProgramFiles%\Schneider Electric`.
- **Interface-agnostic COM execution policy (`src/policy.rs`, `tests/policy_coverage.rs`)**: dangerous operational verbs (`Build*`, `*PCtoPLC*`, `Download*`, `Restore*PLC*`, `Target*Command*`, `SwitchTo*Mode`, `Connect*`, `UpdateDtmPlcLink`, `*Password*` including `CheckSafetyProjectPassword`, `Kill*`/`Terminate*`/`Shutdown*`) now fail closed across any future interface version (`IProject3`, `IApplication2`, etc.), enforced by a golden catalog coverage test.

### Offline XEF/ZEF Integrity, ST Linter & Analysis Accuracy
- **Canonical XSD insertion & `<instanceElementDesc>` preservation (`src/xef/edit.rs`, `src/xef/parse.rs`)**: `insert_root_child` inserts new top-level elements according to `FefExchangeFile.xsd` `<xs:sequence>` order using `roxmltree` ranges; variable `Set`/`Rename`/`Clone` patch in-place preserving `<instanceElementDesc>` and unknown attributes/children; self-closing `<taskDesc/>` expands cleanly; Windows atomic replace uses `sync_all()` + `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`.
- **Encoding round-trip & `.ZEF` binary safety**: added a real 32-entry Windows-1252 (`0x80..=0x9F`) table, XML prolog `encoding="UTF-8"` normalization on write, 256 MiB decompressed XML cap + zip-slip validation, and `ZipWriter::raw_copy_file` with strict error propagation so extra DTM/FDT entries are never silently dropped.
- **Accurate rename & CSV parsing**: `rewrite_variable_references` skips `<FBSource>` locals, rewrites `FFBBlock/@instanceName` and FBD links, preserves comments/CDATA and call formal parameters; `parse_variables_csv` supports RFC 4180 multi-line quoted cells, file-level delimiter detection, and partial-column metadata preservation.
- **IEC 61131-3 ST linter, validator & xref accuracy (`src/xef/st_lint.rs`, `validate.rs`, `xref.rs`)**: split `IEC_KEYWORDS` so real variable/pin names (`IN`, `Q`, `PT`, `PV`, `CV`, `S`, `R`, `ON`, etc.) are valid and tracked; fixed `Arr[i].Field := 1`, `%MW100:=5;`, typed literals (`REAL#1.5+Offset`, `INT#16#FF`), `=>` output bindings, `Motor.Case`, isolated DFB scopes, SFC ST linting, recursive `ARRAY[...] OF <T>` & DDT/DFB type checks, multi-word `%MW` interval overlaps, line-shift-insensitive `diff_validations`, dedicated IL scanning, and DFB `VAR_EXTERNAL` xref resolution.

### COM Runtime Resilience, `ComScope` RAII & Atomic Screens
- **Hang & crash recovery (`src/runtime/mod.rs`, `windows.rs`, `diagnostics.rs`, `main.rs`)**: added `CE_COM_TIMEOUT` (default 120 s) with `CoEnableCallCancellation` / `CoCancelCall` watchdog, wedged-worker detection and fresh worker respawn, bounded `CE_SHUTDOWN_TIMEOUT`, `IMessageFilter` retries for `RPC_E_CALL_REJECTED`/`RPC_E_SERVERCALL_RETRYLATER`, `EXCEPINFO.scode` promotion, dead-server handle purging (`control_expert_disconnected`), `catch_unwind` STA panic isolation, and a non-blocking bounded-channel `stderr` diagnostic logger.
- **RAII `ComScope` & atomic `ce_screens_import` (`src/com_scope.rs`, `src/screens.rs`)**: `ComScope` now implements `Drop` via `Runtime::release_detached` and recursively tracks `$object` handles in `outputs` and arrays; `screens::replace` runs under an exclusive runtime lock, compares canonicalized case-insensitive paths, verifies via a unique temp file, and decodes UTF-16/Windows-1252 `.XFM` files.

### Caching, Rendering, Architecture & LLM Ergonomics
- **Modular server & async safety (`src/server.rs`, `src/tools/*`, `src/xef/query.rs`)**: decomposed `src/server.rs` (1,726 -> ~280 lines) into 5 composable `#[tool_router]` modules, bounded offline blocking jobs with a 4-permit semaphore + cooperative cancellation flag, skipped COM STA startup under `--profile offline`, typed `ErrorCode` with exhaustive hints, and added `#![deny(clippy::print_stdout)]`.
- **`XefCache` v2, XSD timeout & render bounds (`src/xef/cache.rs`, `xsd.rs`, `render.rs`, `render_png.rs`, `doc.rs`)**: canonical-path cache keying with 256 MiB byte budget, content fingerprinting, singleflight deduplication, poisoned-mutex recovery, and `OnceLock` cached `CrossRefReport`; removed unused `ProjectDoc.raw_xml`; added `CE_XSD_TIMEOUT_SECS` (30 s) and local-only schema resolver; enforced 8192 px / 24 MP canvas caps, Win32 system color mapping, and complete Markdown escaping.
- **Token efficiency, coherent profiles & ranked search (`src/catalog.rs`, `prompts.rs`, `resources.rs`, `suggest.rs`)**: uniform `PageMeta` pagination, global `CE_MCP_MAX_RESPONSE_BYTES` (60 KiB) budget, compact summaries without double-payload bloat for >4 KiB results, dynamic profile/read-only prompt & instruction filtering, `ce://guide/codes` error/lint reference, ranked `ce_api_search` with live policy status and `invocable_only` default, and `#[schemars(range(...))]` limits.

### Multi-Version Onboarding, CI/Release & Binary Footprint
- **Multi-version decoupling (`src/versions/*`, `scripts/extract_typelibs.ps1`, `build_catalog.py`)**: moved COM transport constants into `Profile.com` (`ComQuirks`), resolved `HKCR\CLSID\...\LocalServer32|InprocServer32` + `LoadRegTypeLib` in `ce_probe`, fixed `REG_EXPAND_SZ` expansion and numeric version sorting, and hardened extraction/catalog scripts for variable `pserver.dll` resource counts.
- **Supply-chain CI & smaller release binary (`build.rs`, `Cargo.toml`, `.github/workflows/*`)**: SHA-pinned Actions, least-privilege `permissions`, `--locked` builds, restored `ubuntu-latest` + MSRV `1.90.0` + `cargo-audit` jobs, split `build`/`publish` release workflow with tag-vs-`Cargo.toml` check, pruned 15 unused crates (`170 -> 155`), compacted embedded catalog JSON in `build.rs` (-1.11 MiB), aligned `mcp.json`/`codex-mcp.toml`, and added `tests/cli_bin.rs`.

## [1.0.0] - 2026-12-01

Major upgrade inspired by [`vijeo-mcp`](https://github.com/jcostasuarez/vijeo-mcp), bringing offline-first pure-Rust PLC project analysis, official Control Expert XSD validation, PNG multimodal screen previews, atomic multi-domain batch editing, non-blocking async execution with progress & cancellation, Windows Registry auto-discovery, MCP resources & prompts, tool profiles, standalone CLI diagnostics/CI checking, and static-CRT release packaging alongside the full EcoStruxure Control Expert 15.1 COM/UDE bridge.

### Pure-Rust Offline `.XEF` / `.ZEF` / `.XSY` / `.XFM` Engine (21 New Tools)
- **Zero-COM offline project engine (`src/xef/`)**: reads `.XEF`, `.ZEF` (ZIP archive preserving extra DTM/FDT entries on roundtrip), `.XSY`, `.XVM`, `.XFM`, `.XDD`, `.XDB`, `.XST`/`.XBD`/`.XLD`/`.XIL`/`.XSC`, and `.XTB` files in milliseconds, backed by an mtime/size-keyed in-memory LRU cache (`XefCache`).
- **Executive overview & hardware (`ce_xef_overview`, `ce_xef_hardware`)**: one-call project summary covering CPU part number, rack/slot modules, Ethernet/Modbus networks, variable/DDT/DFB/task/section/screen counts and languages.
- **Variables, DDTs, DFBs & programs (`ce_xef_variables`, `ce_xef_variable_lookup`, `ce_xef_ddts`, `ce_xef_dfbs`, `ce_xef_sections`, `ce_xef_section_read`)**: filtering, pagination (`limit`/`offset`), full ST/IL source, FBD blocks+links, LD rungs/contacts/coils, and SFC steps/actions/transitions.
- **IEC 61131-3 ST linter & cross-references (`ce_xef_st_lint`, `ce_xef_cross_references`, `ce_xef_unused_audit`, `ce_xef_rename_preview`)**: checks block balance, comments/strings, constant writes (`CE2004`), undeclared variables (`CE2005`), project-wide read/write/call usage maps across ST/FBD/LD/SFC/animation tables/screens, unused variables/DDTs/DFBs/empty sections, and safe rename impact previews.
- **Pre-build static validator & official XSD validation (`ce_xef_validate`, `ce_xef_xsd_validate`, `ce_xef_validate_diff`)**: validates IEC identifiers (`CE1001`/`CE1002`), case-insensitive duplicates (`CE1010`), `%MW`/`%MD`/`%MF` 16/32/64-bit memory word overlaps (`CE1030`/`CE1032`), task schedule consistency (`CE2010`/`CE2011`), broken variable links (`CE2005`/`CE3001`/`CE3010`), `FMId` integrity (`CE3020`), and ST syntax (with SARIF 2.1.0 output), plus official Control Expert `SrcXmlSchema/*.xsd` validation (`ce_xef_xsd_validate`) mapping 21 exchange root tags via .NET `XmlSchemaSet` on Windows (with `.ZEF` extraction and UTF-16 prolog normalization).
- **Atomic multi-step transactions & CSV (`ce_xef_batch`, `ce_xef_variables_csv`)**: chains `variables` (`add`/`set`/`delete`/`rename` with reference updates/`clone`), `ddts` (`add`/`delete`), `sections` (`add`/`update`/`delete` ST/IL), `animation_tables` (`anim_tables`: `add`/`update`/`delete`), `dfb_sections` (`update`), and `screens` (`replace_text`/`rebind_variable`) in memory with `dry_run`, `validate_after`, automatic rollback on regressions, roundtrip parse verification, atomic temp-file writes, and `--protect` directory guards.
- **Semantic diff & Markdown docs (`ce_xef_diff`, `ce_xef_doc_export`)**: compares two `.XEF`/`.ZEF`/`.XSY` files (`summary_only` option) and exports full technical documentation in Markdown (`save_to` option).
- **Offline operator screen inspection, SVG & PNG multimodal rendering (`ce_screens_inspect`, `ce_screens_render`)**: decodes `<IOScreen>` geometry/texts/variables, renders SVG 1.1 previews with automatic `out_of_bounds` and `overlap` `layout_issues` detection, and rasterizes PNGs in pure Rust via `resvg` with cached system fonts (`save_png` file output and MCP multimodal `include_image: true` image blocks).

### High-Level Online COM Convenience Wrappers & Shared `ComScope` (4 New Tools)
- Added `ce_project_info`, `ce_project_export_xef` (bridges live `.STU` COM sessions directly into the offline `.XEF` analysis engine), `ce_project_analyze`, and `ce_project_save`, with full `ExecutionPolicy` enforcement.
- Extracted shared RAII `ComScope` (`src/com_scope.rs`) used across both `src/screens.rs` and `src/project_ops.rs` for consistent write-access token handling and reverse-order COM reference release with zero handle leaks.

### MCP Protocol, Async Execution, Auto-Discovery & Standalone CLI
- **RMCP SDK**: upgraded to `rmcp 3.12.0`.
- **Tool profiles**: `--profile full` (43 tools), `--profile offline` / `--offline-only` (27 tools, hides COM session tools), and `--profile compact` (17 essential tools).
- **Non-blocking execution, cooperative cancellation & `notifications/progress`**: heavy offline tools execute on `tokio::task::spawn_blocking` threads with cooperative cancellation checks and MCP `notifications/progress` updates when a client supplies a `progressToken`.
- **Windows Registry & Program Files auto-discovery (`src/versions/discovery.rs`)**: scans `HKLM\SOFTWARE\WOW6432Node\Schneider Electric`, `HKLM\SOFTWARE\Schneider Electric`, and `Program Files` folders for Control Expert / Unity Pro installations, inspects `pserver.dll` `ProductVersion` and `SrcXmlSchema` XSD counts, resolves `Profile::resolved_install_dir()`, and reports `discovered_installations` in `--doctor --json`.
- **Multi-version readiness (`src/versions/`)**: generalized `Profile` registry (`major`/`minor` fields, `Profile::supported_versions()`, `Profile::all()`, generic `major.minor` runtime version matching, and `Profile::resolve()` with `Exact` / `OfflineFallback` status), `--ce-version auto` auto-detection default across MCP server/CLI/`--doctor --json`, and parameterized catalog extraction scripts (`scripts/extract_typelibs.ps1 -Version -InstallDir -OutFile`, `scripts/build_catalog.py --version --install-dir --input --output`) for one-command onboarding of future Control Expert 15.2 / 15.3 / 16.0+ releases.
- **3 MCP Resources** (`ce://guide/offline-xef`, `ce://guide/com-automation`, `ce://guide/screens-and-policy`) and **5 MCP Prompts** (`audit_plc_project`, `document_plc_project`, `review_io_and_addresses`, `analyze_section_logic`, `refactor_variable`).
- **Levenshtein *"Did you mean...?"* suggestions & structured recovery hints**: wired into unknown APIs, interfaces, coclasses, enums, parameter names, variables, sections, DDTs, and screens (`Error.hint`).
- **Standalone CLI commands**: `--doctor [--json]`, `--bench <path> [--json]`, and headless CI `check <path> [--format text|json|sarif] [--fail-on-warnings] [--include-unused]`, plus `--protect <dir>` write guards, `-V`/`--version`, `Ctrl+C` graceful STA shutdown, and LTO/strip release profile.

### Packaging, Static CRT & CI/Release Workflows
- **Static CRT Windows x64 binary**: configured `.cargo/config.toml` with `-C target-feature=+crt-static` for `x86_64-pc-windows-msvc` so release binaries run without external VC++ Redistributable DLLs.
- **GitHub Actions CI & Release (`.github/workflows/ci.yml`, `.github/workflows/release.yml`)**: SHA-pinned, least-privilege workflows covering formatting, Clippy `-D warnings`, tests, `--release --locked` build, and `scripts/smoke_mcp.py` on `windows-latest`, MSRV `1.90.0` verification, `cargo-audit` advisory scanning, cross-platform Clippy/test on `ubuntu-latest`, and split `build`/`publish` `v*` tag release publishing of `controlexpert-com-mcp-<version>-win-x64.zip` + `.sha256` with provenance attestation.
- **Local release helper (`scripts/release.ps1`) & expanded smoke tests (`scripts/smoke_mcp.py`)**: automated check/build/smoke/zip packaging with locked-binary `.old.exe` rotation, plus offline smoke coverage for `full`/`offline`/`compact` profiles, `--doctor --json`, `check --format sarif`, and `--bench --json`.

## [0.2.0] - 2026-11-04

First public release. Earlier versions (0.1.x) were never published; the **Changed** section only matters if you configured one of them.

### Added
- Catalog-driven MCP server (RMCP 3.5.1, stdio) for the EcoStruxure Control Expert 15.1 COM/UDE API (1,277 operations from 120 interfaces and 17 type libraries, 1,178 invocable through `IDispatch`).
- Headless sessions through the broker (`ce_session_start`), validated with `Version=15.1` and `IsVisible=0`, and an on-demand read-only viewer (`ce_viewer_open`).
- `ce_screens_export` and `ce_screens_import` for operator screens inside `.XFM` files, with module backup, restore on failure, and re-export verification.
- Startup execution policy (`CE_MCP_ALLOW_*`) keeping build, PLC connection, PLC write, security administration, and private APIs blocked unless explicitly unlocked, plus simulator verification before transfers.
- Windows static-CRT release build (`x86_64-pc-windows-msvc`) attached to GitHub Releases.

### Changed
- **Breaking:** policy environment variables renamed to `CE_MCP_ALLOW_BUILD`, `CE_MCP_ALLOW_PLC_CONNECTION`, `CE_MCP_ALLOW_PLC_WRITE`, `CE_MCP_ALLOW_SECURITY_ADMIN`, and `CE_MCP_ALLOW_PRIVATE_APIS` (replacing `SCE_ALLOW_BUILD` and `SCE_ALLOW_PLC_TRANSFER`).

### Fixed
- `ce_screens_import` listed each changed screen twice in `differences` when two or more screens changed.

[1.2.0]: https://github.com/jcostasuarez/controlexpert-com-mcp/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/jcostasuarez/controlexpert-com-mcp/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/jcostasuarez/controlexpert-com-mcp/compare/v0.2.0...v1.0.0
[0.2.0]: https://github.com/jcostasuarez/controlexpert-com-mcp/releases/tag/v0.2.0
