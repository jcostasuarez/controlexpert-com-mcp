# controlexpert-com-mcp

[![Platform](https://img.shields.io/badge/platform-Windows%20x64-0078D6)](#build-and-run)
[![Language](https://img.shields.io/badge/Rust-100%25%20native-DEA584)](#build-and-run)
[![MCP](https://img.shields.io/badge/MCP-44%20tools%20%7C%2027%20offline%20%7C%2018%20compact-2ea44f)](#tools)

An offline-first and COM/UDE automation **Model Context Protocol (MCP)** server over `stdio` for **EcoStruxure Control Expert** (ships with the 15.1 COM/UDE catalog and `--ce-version auto` auto-detection; offline XML engine works across Unity Pro & Control Expert 14.x/15.x/16.x), written in pure Rust with **RMCP 3.17.1**.

> **Unofficial project.** It is not affiliated with, endorsed by or supported by Schneider Electric. EcoStruxure and Control Expert are trademarks of their respective owners and are used here only to describe compatibility.

### What It Offers

- **Offline-first in milliseconds (even without Control Expert installed)**: reads, validates, lints, diffs, documents, renders, and atomically edits `.XEF`, `.ZEF` (ZIP archive preserving DTM/FDT binary entries byte-for-byte via `raw_copy_file`), `.XSY`, `.XVM`, `.XFM`, `.XDD`, `.XDB`, `.XST`/`.XBD`/`.XLD`/`.XTB` files directly in pure Rust with a canonical-path, singleflight, byte-budgeted (256 MiB) `XefCache` and cached `OnceLock` cross-references.
- **Pre-build static validator, official XSD validation & IEC 61131-3 ST linter**: detects invalid IEC identifiers (while allowing real Control Expert pin/variable names like `IN`, `Q`, `PT`, `PV`, `CV`, `S`, `R`, `ON`), case-insensitive duplicates, multi-word `%MW`/`%MD`/`%MF` interval overlaps (including arrays, strings, and DDTs), broken variable links across ST/IL/FBD/LD/SFC/animation tables/screens, isolated DFB scopes, `Arr[i].Field` chains, `=>` output bindings, constant assignments, and unbalanced ST blocks — plus timeout-guarded official Control Expert `SrcXmlSchema/*.xsd` validation (`ce_xef_xsd_validate`) and headless CI checking (`check --format sarif`).
- **Atomic offline batch transactions (`ce_xef_batch`)**: chains `variables`, `ddts`, `sections`, `animation_tables`, `dfb_sections`, and `screens` edits in memory, inserts top-level XML elements in canonical `FefExchangeFile.xsd` `<xs:sequence>` order, preserves `<instanceElementDesc>` initializations in-place, normalizes Windows-1252 / UTF-16 prologs to UTF-8, validates before/after (`validation_diff` insensitive to line-number shifts), rolls back automatically on regressions, and writes atomically via Win32 `MoveFileExW` under a unified `PathPolicy`.
- **Unified write security (`PathPolicy`) & read-only mode**: `--read-only` / `CE_MCP_READ_ONLY=1` hides and blocks all mutating tools; `--protect` / `CE_MCP_PROTECT` (plus auto-protected Control Expert install dir and `%CommonProgramFiles%\Schneider Electric`) and `--allow-root` / `CE_MCP_ALLOW_ROOTS` guard every write path including `ce_api_call`, `ce_screens_export`/`import`, and in-place `ce_project_save`, rejecting symlinks/reparse points and defaulting to `overwrite: false`.
- **Visual operator screen SVG & PNG multimodal preview & safe `.XFM` roundtrip**: inspects and renders `<IOScreen>` to SVG 1.1 and pure-Rust PNG (`save_png`, MCP multimodal `include_image: true`) with canvas bounds (`8192 px` / `24 MP`), Win32 system-color mapping, and `out_of_bounds` / `overlap` detection (`ce_screens_inspect`, `ce_screens_render`), alongside serialized atomic COM delete-and-reimport replacement (`ce_screens_export`, `ce_screens_import`).
- **Resilient COM/UDE 15.1 automation & Windows Registry auto-discovery**: embeds the compacted 15.1 type-library catalog (1,277 operations across 120 interfaces and 17 type libraries; 1,178 IDispatch contracts), verifies the registered `HKCR\CLSID\...\LocalServer32|InprocServer32` binary and `LoadRegTypeLib` metadata, provides RAII `Drop` `ComScope` wrappers (`ce_project_info`, `ce_project_export_xef`, `ce_project_analyze`, `ce_project_save`), guards against COM hangs/crashes with `CE_COM_TIMEOUT` (`CoCancelCall`), `IMessageFilter` retries, `catch_unwind` STA isolation, and non-blocking diagnostic logging, and enforces interface-agnostic `CE_MCP_ALLOW_*` execution policies.
- **Full MCP ergonomics & token efficiency**: `--profile full|offline|compact` (offline skips spawning the COM STA thread; prompts/instructions adapt dynamically to enabled tools), 3 listed MCP Resources (`ce://guide/*`) plus `ce://guide/codes` error/diagnostic reference, 5 MCP Prompts, uniform `PageMeta` pagination, global `CE_MCP_MAX_RESPONSE_BYTES` (60 KiB) guard, single-payload summaries for large results, ranked `ce_api_search` with live policy status, bounded `spawn_blocking` concurrency with cooperative cancellation and `notifications/progress`, Levenshtein *"Did you mean...?"* suggestions, typed `ErrorCode` hints, CLI `--doctor` / `--bench` / `check`, and standalone static-CRT Windows x64 builds.

---

## Build and Run

Requirements: Rust 1.90 or later. `.cargo/config.toml` links the Windows MSVC runtime statically (`+crt-static`), producing a self-contained `controlexpert-com-mcp.exe` with no external VC++ Redistributable dependency. Offline `.XEF`/`.ZEF`/`.XSY`/`.XFM` tools and the catalog work without Control Expert; COM/UDE calls and `ce_xef_xsd_validate` require Windows and a local Control Expert 15.1 installation.

```powershell
cargo build --release
.\target\release\controlexpert-com-mcp.exe --version
.\target\release\controlexpert-com-mcp.exe --doctor
```

### Command-Line Options

| Option | Description |
|---|---|
| `--profile <full\|offline\|compact>` | Exposed MCP tool profile: `full` (**44**), `offline` (**27**, skips spawning COM STA), or `compact` (**18** essential tools) |
| `--offline-only` | Alias for `--profile offline` (hides COM session tools) |
| `--read-only` | Read-only mode (also `CE_MCP_READ_ONLY=1`): hides/blocks all mutating tools and file exports |
| `--ce-version <auto\|15.1>` | Control Expert profile version (`=` form supported): `auto` (default — auto-detects the highest supported local install and falls back to offline mode if none match) or an explicit version such as `15.1` |
| `--slow-call-ms <ms>` | Diagnostic wait warning interval for slow COM calls (default: `10000`) |
| `--protect <dir>` | Write-protected absolute directory where offline/COM/save writes are refused (repeatable; also `CE_MCP_PROTECT`) |
| `--allow-root <dir>` | Restrict all file writes to inside one of the specified absolute roots (repeatable; also `CE_MCP_ALLOW_ROOTS`) |
| `--doctor [--json]` | Checks Windows Registry & Program Files `discovered_installations`, `supported_versions`, resolved `ce_profile`, `pserver.dll`, `SrcXmlSchema`, required env vars, `IntegrityCheck.err`, catalog, and policy |
| `--bench <path> [--json]` | Cold vs. warm `XefCache` benchmark (parse, overview, cross-refs, static validate, unused audit) |
| `check <path> [--format text\|json\|sarif] [--fail-on-warnings] [--include-unused]` | Headless CI static validator (exit `0` pass, `1` errors/warnings, `2` CLI/IO error) |
| `-V`, `--version` | Prints the version and exits |
| `-h`, `--help` | Prints usage and exits |

### Runtime Environment Tuning

| Environment Variable | Default | Purpose |
|---|---|---|
| `CE_MCP_READ_ONLY` | `0` | Set to `1` to enforce read-only mode (same as `--read-only`) |
| `CE_MCP_PROTECT` | *(empty)* | `;`-separated (Windows) / `:`-separated (Unix) list of additional write-protected absolute directories |
| `CE_MCP_ALLOW_ROOTS` | *(empty)* | `;`-separated / `:`-separated list of allowed absolute root directories for file writes |
| `CE_COM_TIMEOUT` | `120` | Seconds before an active COM call is cancelled via `CoCancelCall` (`0` disables) |
| `CE_SHUTDOWN_TIMEOUT` | `135` | Hard shutdown deadline in seconds before aborting a wedged COM worker |
| `CE_XSD_TIMEOUT_SECS` | `30` | Timeout in seconds for `ce_xef_xsd_validate` PowerShell `.NET XmlSchemaSet` subprocess |
| `CE_MCP_MAX_RESPONSE_BYTES` | `61440` | Global response byte budget (60 KiB) before structured truncation with pagination hint |

### MCP Client Configuration

`mcp.json` and `codex-mcp.toml` contain ready-to-use stdio configurations.

```json
{
  "mcpServers": {
    "control-expert": {
      "command": "C:\\path\\to\\controlexpert-com-mcp\\target\\release\\controlexpert-com-mcp.exe",
      "args": ["--ce-version", "auto"],
      "env": {
        "CommonProgramFiles": "C:\\Program Files\\Common Files",
        "CommonProgramFiles(x86)": "C:\\Program Files (x86)\\Common Files",
        "CommonProgramW6432": "C:\\Program Files\\Common Files",
        "ProgramFiles": "C:\\Program Files",
        "ProgramFiles(x86)": "C:\\Program Files (x86)",
        "ProgramW6432": "C:\\Program Files",
        "CE_MCP_ALLOW_BUILD": "0",
        "CE_MCP_ALLOW_PLC_CONNECTION": "0",
        "CE_MCP_ALLOW_PLC_WRITE": "0",
        "CE_MCP_ALLOW_SECURITY_ADMIN": "0",
        "CE_MCP_ALLOW_PRIVATE_APIS": "0"
      }
    }
  }
}
```

> Add `"--profile", "offline"` if you only inspect/edit `.XEF`/`.ZEF`/`.XSY`/`.XFM` files without Control Expert COM (**27 tools**), or `"--profile", "compact"` to expose only the **17** essential tools.

The six Windows folder variables (`CommonProgramFiles*`, `ProgramFiles*`) are required for Control Expert 15.1's COM integrity check (`IntegrityCheckHash.dll`). Installation paths are auto-discovered from the Windows Registry (`HKLM\SOFTWARE\WOW6432Node\Schneider Electric`, `HKLM\SOFTWARE\Schneider Electric`) and standard `Program Files` locations, falling back to the default 15.1 path. Run `--doctor` to inspect `discovered_installations` and verify environment readiness.

---

## Tools

> **44 tools** in `--profile full` · **27 tools** in `--profile offline` · **18 tools** in `--profile compact` · **3 MCP Resources** (`ce://guide/offline-xef`, `ce://guide/com-automation`, `ce://guide/screens-and-policy`) · **5 MCP Prompts** (`audit_plc_project`, `document_plc_project`, `review_io_and_addresses`, `analyze_section_logic`, `refactor_variable`).

Heavy offline operations (parsing, validation, XSD validation, diffing, doc export, batch transactions, and SVG/PNG rendering) execute on blocking worker threads (`tokio::task::spawn_blocking`) with cooperative request cancellation and MCP `notifications/progress` updates whenever the client supplies a `progressToken`, keeping the stdio transport responsive.

### Offline `.XEF` / `.ZEF` / `.XSY` / `.XFM` Tools (21 tools — No COM Required)

| Tool | What It Does |
|---|---|
| `ce_xef_overview` | One-call executive summary: header, CPU/hardware, networks, variable/DDT/DFB/task/section/screen counts and languages. |
| `ce_xef_hardware` | PLC CPU, rack/drop/slot modules (`<IOConf>`), and Ethernet/Modbus networks (`<comm>`). |
| `ce_xef_variables` | Lists/filters variables (`text`, `type_name`, `address`, `has_address`, `is_constant`) with `limit`/`offset` pagination. |
| `ce_xef_variable_lookup` | Looks up one variable (case-insensitive) with cross-reference sites and Levenshtein suggestions on miss. |
| `ce_xef_ddts` | Inspects Derived Data Types (structures and arrays) with optional text filter. |
| `ce_xef_dfbs` | Inspects Derived Function Blocks (inputs, inouts, outputs, locals, internal sections, optional `include_source`). |
| `ce_xef_sections` | Lists tasks and program sections (ST, IL, FBD, LD, SFC, LL984) with `task`/`language`/`text` filters and pagination. |
| `ce_xef_section_read` | Reads full ST/IL source, FBD blocks+links, LD rungs/contacts/coils, or SFC steps/actions/transitions. |
| `ce_xef_st_lint` | IEC 61131-3 ST static linter on a project, a single section, or a standalone `code` snippet. |
| `ce_xef_cross_references` | Usage map across ST/IL/FBD/LD/SFC, DFB bodies, animation tables, and operator screens (`only_unused`, `only_broken`, pagination). |
| `ce_xef_unused_audit` | Audits unused variables, unused DDTs, unused DFBs, and empty sections. |
| `ce_xef_rename_preview` | Previews IEC identifier validity, collisions, and every affected container before renaming a variable. |
| `ce_xef_validate` | Pre-build static validator: IEC identifiers, duplicates, `%MW`/`%MD`/`%MF` word overlaps, broken refs, task schedule, `FMId`s, ST lint. |
| `ce_xef_xsd_validate` | Validates `.XEF`/`.ZEF`/`.XSY`/`.XFM`/`.XDD`/`.XDB`/`.XST`/`.XBD`/`.XLD`/`.XTB` against Control Expert's official `SrcXmlSchema/*.xsd` schemas via .NET `XmlSchemaSet` (Windows; uses auto-discovered install dir or custom `schema_dir`). |
| `ce_xef_validate_diff` | Compares validation diagnostics before vs. after between two `.XEF`/`.ZEF` files (`added`, `resolved`, `regression`). |
| `ce_xef_diff` | Compares two `.XEF`/`.ZEF`/`.XSY` files and tells a change of logic or execution order from one of comments, drawing or configuration (`summary_only` option). |
| `ce_xef_doc_export` | Generates complete Markdown technical documentation with optional `save_to`. |
| `ce_xef_batch` | Atomic multi-step in-memory transaction (`variables`, `ddts`, `sections`, `animation_tables`, `dfb_sections`, `screens`) with `dry_run`, `validate_after`, rollback, and roundtrip verification. |
| `ce_xef_variables_csv` | Exports variables to CSV or bulk-imports CSV into `.XEF`/`.ZEF`/`.XSY` (`replace_existing`, `dry_run`, `save_as`). |
| `ce_screens_inspect` | Inspects `<IOScreen>` operator screens offline (dimensions, decoded geometry/texts, `varAnim`/`varPilot` links). |
| `ce_screens_render` | Renders `<IOScreen>` to SVG 1.1 and pure-Rust PNG (`save_svg`, `save_png`, MCP multimodal `include_image: true`) with `out_of_bounds` / `overlap` `layout_issues` detection. |

### High-Level COM Project Helpers (4 tools)

| Tool | What It Does |
|---|---|
| `ce_project_info` | One-call summary of the open COM project (name, file path, version, signature, build state, object counts). |
| `ce_project_export_xef` | Exports the open `.STU` project to `.ZEF` or `.XEF` (M580: `.ZEF` only) and returns its offline executive overview immediately. |
| `ce_project_analyze` | Runs `IProject.Analyze` (always allowed by policy) and returns its errors and warnings and the build state. |
| `ce_project_check` | Takes a `.ZEF`/`.XEF` through Control Expert and back in one call: validate, import, analyze, build, export and compare. |
| `ce_project_save` | Saves the open project (`Save` or `SaveAs`) with `--protect` directory guard. |

### Catalog & Low-Level COM/UDE Tools (18 tools — 100% Backward Compatible)

| Tool | Use |
|---|---|
| `ce_info` | Version, profile, offline engine status, catalog summary, execution policy, resources/prompts, and workflow. |
| `ce_catalog_list` | Paginated list of libraries, interfaces, coclasses or enumerations. |
| `ce_api_search` | Searches operations by words and/or interface. |
| `ce_api_describe` | Full contract, transport availability and execution policy. |
| `ce_interface_describe` | GUID, members, location and indicative access path. |
| `ce_enum_describe` | Exact names and values of an enumeration (with Levenshtein suggestions on miss). |
| `ce_probe` | Reads installed `pserver.dll` version without opening projects. |
| `ce_runtime_status` | Phase, duration and queue status without going through COM. |
| `ce_session_start` | Starts headless Control Expert 15.1 (`IsVisible=0`), optionally opening a `.STU` project. |
| `ce_viewer_open` | Opens a read-only (`psrHmiReadOnly`) view of the agent's own session on request. |
| `ce_object_create` | Activates a catalogued coclass and returns a handle. |
| `ce_api_call` | Invokes any catalogued IDispatch method or property accessor with named parameters. |
| `ce_screens_export` | Exports a top-level functional module's screens to `.XFM` via COM. |
| `ce_screens_import` | Safely replaces a screens-only functional module with backup, verification, and rollback. |
| `ce_object_query` | `QueryInterface` for a secondary IDispatch interface (e.g. `IConfiguration2`, `IProject3`). |
| `ce_objects` | Lists COM handles retained by this process. |
| `ce_object_release` | Releases one COM handle. |
| `ce_reset` | Releases every COM handle. |

---

## Execution Policy

The COM policy is locked at process startup via environment variables (exact value `"1"` unlocks; anything else stays blocked). Rules match dangerous verbs **across any interface version** (so future `IProject3`/`IApplication2` members fail closed by default) and are verified by a golden catalog test (`tests/policy_coverage.rs`):

| Capability | Operations | Default | Unlock |
|---|---|---|---|
| Build | `Build*`, `Rebuild*` across `IProject*` or any interface | Blocked | `CE_MCP_ALLOW_BUILD=1` |
| PLC connection | Non-simulator `TargetConnectionOpen*`, `SafetyTargetConnectionOpen`, `Connect*`, `UpdateDtmPlcLink` | Blocked | `CE_MCP_ALLOW_PLC_CONNECTION=1` |
| Simulator connection | `TargetConnectionOpen` with `target=psrConnectToSimulator` | Allowed | — |
| PLC write | `*PCtoPLC*`, `Download*`, `Restore*PLC*`, `Target*Command*` to non-simulator; `SwitchTo*Mode` | Blocked | `CE_MCP_ALLOW_PLC_WRITE=1` |
| Simulator write | Same transfers/commands after live verification of simulator target | Allowed | — |
| Security administration | `UnitySecurityServer`, `CsConfigMgr`, and any `*Password*` member (including `CheckSafetyProjectPassword`) | Blocked | `CE_MCP_ALLOW_SECURITY_ADMIN=1` |
| Private APIs | Categories `private`, `internal`, `tests` | Blocked | `CE_MCP_ALLOW_PRIVATE_APIS=1` |
| Process termination | `Kill*`, `Terminate*`, `Shutdown*`, `ExitPServer` | Always blocked | None |
| Editable UI | `DisplayStart` other than `psrHmiReadOnly`, `DisplayEditor*`, etc. | Always blocked | None |
| Analysis | `Analyze`, `InfoBuildState`, `TransferAllPLCToPC`, `SaveDataFromPLC` | Allowed | — |

---

## Adding Support for Another Control Expert Version (15.2 / 15.3 / 16.0+)

> **Note:** The pure-Rust offline `.XEF`/`.ZEF`/`.XSY`/`.XFM` engine already works across **Unity Pro & Control Expert 14.x / 15.x / 16.x** without a version-specific COM catalog.

Adding COM/UDE automation support for another Control Expert release requires no changes to the MCP server or COM transport — only a new version profile in 3 steps:

1. **Extract type libraries and build the catalog** on a Windows machine where the target Control Expert version is installed (read-only metadata extraction; does not launch Control Expert):
   ```powershell
   powershell -NoProfile -File scripts/extract_typelibs.ps1 -Version 15.2
   python scripts/build_catalog.py --version 15.2
   ```
   Pass `-InstallDir` / `-OutFile` or `--install-dir` / `--input` / `--output` if Control Expert is installed in a non-default directory.

2. **Add `src/versions/vX_Y.rs`** (for example `src/versions/v15_2.rs`) exporting `pub const PROFILE: Profile` with its `major`/`minor` version, default install path, embedded catalog JSON, and `ComQuirks` (reusing `v15_1::COM_QUIRKS` if unchanged):
   ```rust
   use super::{v15_1::COM_QUIRKS, Profile};

   pub const DEFAULT_INSTALL_DIR: &str =
       r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.2";

   pub const PROFILE: Profile = Profile {
       version: "15.2",
       major: 15,
       minor: 2,
       install_dir: DEFAULT_INSTALL_DIR,
       catalog_json: include_str!("../../control_expert_15_2_api_catalog.json"),
       com: COM_QUIRKS,
   };
   ```

3. **Register the profile in `src/versions/mod.rs`** (`pub mod v15_2;` and append `&v15_2::PROFILE` to `REGISTERED_PROFILES` — `Profile::supported_versions()`, `Profile::all()`, and `Profile::select()` derive automatically) and run the verification suite:
   ```powershell
   cargo fmt --all -- --check
   cargo clippy --locked --all-targets -- -D warnings
   cargo test --locked --all-targets
   ```

---

## Verification

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --release --locked
.\target\release\controlexpert-com-mcp.exe --doctor
python scripts/smoke_mcp.py --exe target/release/controlexpert-com-mcp.exe
python scripts/smoke_mcp.py --exe target/release/controlexpert-com-mcp.exe --live
python scripts/smoke_mcp.py --exe target/release/controlexpert-com-mcp.exe --live --session --eof-cleanup
```

## Packaging & CI

- **Static CRT**: `.cargo/config.toml` enables `-C target-feature=+crt-static` for `x86_64-pc-windows-msvc`, producing a standalone Windows x64 binary with no external VC++ Redistributable DLLs.
- **Local release packaging (`scripts/release.ps1`)**: runs `cargo fmt`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked --all-targets`; safely renames a locked `target\release\controlexpert-com-mcp.exe` to `.old.exe` (with timestamp fallback) if in use by an MCP client; builds `--release --locked`; runs `scripts/smoke_mcp.py`; and produces `dist\controlexpert-com-mcp-<version>-win-x64.zip` + `.sha256`. Supports `-Version`, `-SkipChecks`, `-SkipSmoke`, and `-Python`.
- **GitHub Actions CI (`.github/workflows/ci.yml`)**: SHA-pinned, least-privilege (`contents: read`) workflow validating formatting, Clippy `-D warnings`, tests, `--release --locked` build, and `scripts/smoke_mcp.py` on `windows-latest`, MSRV `1.90.0` compatibility, cross-platform `cargo clippy` & `cargo test` on `ubuntu-latest`, and `cargo-audit` RustSec advisory scanning (for local dependency/license checks, run `cargo audit` or `cargo deny check advisories`).
- **GitHub Actions Release (`.github/workflows/release.yml`)**: triggered on `v*` tags (and `workflow_dispatch`), verifies tag-vs-`Cargo.toml` version parity, runs validation, `--release --locked` build, and smoke tests on `windows-latest` with read-only permissions, packages `controlexpert-com-mcp-<version>-win-x64.zip` + `.sha256` (`exe`, `README.md`, `CHANGELOG.md`, `LICENSE`, `mcp.json`, `codex-mcp.toml`) via `scripts/release.ps1`, and publishes GitHub Release assets with build provenance attestation in a separate minimal `publish` job.

See [CHANGELOG.md](CHANGELOG.md) for full release notes.

## License

MIT.
