# Changelog

All notable changes to `controlexpert-com-mcp` are documented in this file.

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

[1.0.0]: https://github.com/jcostasuarez/controlexpert-com-mcp/compare/v0.2.0...v1.0.0
[0.2.0]: https://github.com/jcostasuarez/controlexpert-com-mcp/releases/tag/v0.2.0
