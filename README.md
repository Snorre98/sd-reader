# sd-reader

A Rust + Ratatui terminal application that copies photos from a mounted SD card
into the operating system's **Pictures** folder, organised into camera/date
subfolders. Linux and macOS are supported.

The default folder layout is:

```text
~/Pictures/SONY_ILCE-7C/2026/2026-12-17/DSC00001.JPG
```

The application's intake policy, media catalog, folder-layout fields, metadata
resolution rules and workflow are defined in an explicit model and generated
by a small MDE toolchain. The runtime uses that generated code; it is not an
after-the-fact sketch.

## Highlights

- **Safe by default:** copies only; the card is never modified unless
  *Delete after verify* is explicitly enabled and confirmed.
- **Verified copies:** each file is streamed into a hidden `.sd-reader-*.part`
  file in the target directory, checked with BLAKE3, flushed, and atomically
  renamed without overwriting an existing file. Source modification times are
  preserved.
- **Content-aware conflicts:** identical destination files are skipped;
  collisions with different content get a numeric suffix (`_1`, `_2`, ...).
- **Staging archive:** every leaf destination folder gets a visible `_archive/`
  folder. Files moved there are skipped as already archived on later transfers
  and are never deleted by the app.
- **EXIF organisation:** camera make/model and capture date are read from EXIF
  (`DateTimeOriginal`, then digitized/modified date), with file mtime and
  `Unknown Camera` fallbacks.
- **Cross-platform discovery:** Linux media roots and macOS `/Volumes` are
  scanned for mounted cards containing `DCIM`; removable disks are ranked first.
- **macOS-aware scanning:** dotfiles and AppleDouble `._*` files, `.DS_Store`,
  `.Spotlight-V100`, and similar metadata are ignored; planned name collisions
  are reserved case-insensitively for APFS/HFS+ destinations.
- **Responsive TUI:** scanning, duplicate checks and copying run on worker
  threads. A transfer can be cancelled safely; quitting during work asks first.

## Requirements

- Linux or macOS with a terminal supporting 256 colours and box-drawing
  characters. Minimum supported terminal size is 72×20 (80×24 recommended).
- Rust 1.95 or newer (required by the pinned `sysinfo` release).
- A mounted card with a `DCIM` folder. The app does **not** mount or eject
  cards; it relies on the desktop's automounter (Linux
  `/run/media/<user>/...` or `/media/<user>/...`; macOS `/Volumes/...`).
- On macOS, the first scan or write may trigger *Files & Folders* /
  *Removable Volumes* privacy prompts. Grant access to your terminal if asked.

Runtime dependencies are all pure Rust/Cargo crates; no `exiftool` or other
external programs are required.

## Installation

### One-command install & upgrade (Linux + macOS)

```sh
./install.sh
```

`./install.sh` is idempotent (safe for fresh setup and upgrades):

1. Checks that the platform is Linux or macOS and that `cargo`/`rustc` are
   available (including `~/.cargo/bin` if it is not yet on `PATH`).
2. Builds the release binary with `cargo build --release --locked --bin sd-reader`.
3. Atomically installs `~/.local/bin/sd-reader` and verifies it with `--version`.

Options:

```text
--bin-dir <dir>   Install somewhere other than ~/.local/bin
--uninstall       Remove the installed binary; photos and the checkout are untouched
-h, --help        Show usage
```

`SD_READER_BIN_DIR` and `SD_READER_TARGET_DIR` override the default install and
Cargo target directories. sd-reader is a foreground TUI with no daemon, service,
database, or config file, so none are installed. Re-running `./install.sh`
replaces the binary; `./install.sh --uninstall` removes only
`<bin-dir>/sd-reader` and never touches your Pictures folder.

## Running

```sh
cargo run --release
```

Optional arguments:

```text
--source PATH     Card mount root or a DCIM directory (default: auto-detect)
--dest PATH       Destination directory (default: the OS Pictures directory)
--layout TEMPLATE Folder layout template (default from the generated model)
```

Examples:

```sh
# Explicit card and destination
cargo run --release -- --source /run/media/snorre/4A21-0000

# macOS volume, custom destination
cargo run --release -- --source /Volumes/EOS_DIGITAL --dest ~/Pictures/Imports

# Custom layout
cargo run --release -- --layout '{camera}/{year}/{year}-{month}-{day}'
```

The default destination comes from `dirs::picture_dir()`: XDG Pictures on
Linux (falling back to `$HOME/Pictures`) and `~/Pictures` on macOS. `--dest`
accepts a leading `~`.

### Keys

| Key | Action |
| --- | --- |
| `j`/`k`, arrows, `PgUp`/`PgDn`, `Home`/`End` | Move through the file table |
| `Space` | Toggle the current file |
| `a` | Select all / select none |
| `e` | Edit the layout template (validated live, with preview) |
| `c` | Cycle conflict policy |
| `d` | Toggle delete-after-verify (off by default) |
| `Enter` or `t` | Open transfer confirmation |
| `r` | Rescan the card(s) |
| `Esc` | Cancel a transfer, or dismiss a result screen |
| `?` | Help |
| `q` or `Ctrl+C` | Quit (asks first while scanning, planning or copying) |

During a transfer, the confirmation dialog shows the selected count, size,
destination, template and policy. Enabling delete mode changes the dialog border
and warning text.

### Layout templates

Templates are relative folder paths inside the destination directory. Available
fields come from the generated model:

| Field | Example | Meaning |
| --- | --- | --- |
| `{camera}` | `SONY_ILCE-7C` | EXIF Make + Model, sanitized into one folder name |
| `{year}` | `2026` | Four-digit capture year |
| `{month}` | `12` | Two-digit month |
| `{day}` | `17` | Two-digit day |
| `{date}` | `2026-12-17` | ISO calendar date |

Rules enforced by both the MDE validator and the runtime editor:

- no leading/trailing `/`, no empty, `.` or `..` components;
- at most 16 folder components, each at most 64 characters;
- literal characters limited to letters, digits, spaces, `_`, `-`, `.`;
- only fields known to the generated `LayoutField` enum;
- trailing/leading whitespace around the whole template is trimmed.

The original filename is preserved and appended after the rendered folder.
Camera labels are sanitized (spaces/illegal characters become `_`; leading and
trailing dots/underscores are stripped), so EXIF values cannot escape the
destination folder.

### Staging folders (`_archive`)

Each leaf folder that directly holds photos gets a visible `_archive/`
subfolder on the first confirmed transfer that reaches it:

```text
~/Pictures/SONY_ILCE-7C/2026/2026-12-17/
├── DSC00001.JPG
├── DSC00002.JPG
└── _archive/          <- always created, normally empty
```

- Created in leaf/date folders only, not in camera, year or destination-root
  folders. Every leaf folder reached by the plan is covered, including folders
  whose files are all skipped.
- Existing `_archive` folders and their contents are never modified, moved or
  deleted. The app only ever creates the folder if it is missing.
- If `_archive` is a file or symlink, it is not followed or overwritten; copies
  still proceed and the completed screen reports the staging-folder issue.
- **Already-archived detection:** when the normal target file is missing, the
  planner looks inside that folder's `_archive` for an identical file (size
  first, then BLAKE3; filename does not have to match). A match is reported as
  **Already archived** and is not copied back into the date folder. This check
  applies under every conflict policy.
- An already-archived match **never deletes the SD source**, even when
  delete-after-verify is enabled; the archive is staging for manual deletion.
- If the normal target exists, normal conflict rules apply and `_archive` is not
  consulted. Hidden entries, subfolders and symlinks inside `_archive` are
  ignored for matching.
- The app never empties `_archive`; delete its contents yourself when ready.

The folder name comes from `archive_dir "_archive";` in the M1 defaults and is
generated as `ARCHIVE_DIR_NAME`; a literal layout component may not reuse it.

### Conflict and delete policies

| Policy | Behaviour |
| --- | --- |
| **Skip identical** (default) | Existing target with same size and BLAKE3 hash: skip. Existing target with different content or type: copy with `_1`, `_2`, ... suffix. |
| **Rename collisions** | Any existing or batch-colliding target gets a numeric suffix; identical files are copied again under the new name. |
| **Skip existing** | Any existing target name is skipped without hashing. |

Planned batch names are reserved case-insensitively, so `DSC00001.JPG` and
`dsc00001.jpg` in one batch cannot collide on APFS or macOS volumes.

**Delete after verify** is off by default. When enabled:

- a copied file's source is removed only after the copy has been verified and
  atomically moved into place;
- an identical skipped duplicate's source is removed only after re-verifying
  that source and destination still match at execution time;
- skipped-existing files and already-archived matches are never removed;
- deletion failures are reported per file, with the verified copy kept.

An empty `_archive/` folder is also created in folders where all selected files
were skipped, so every folder a transfer touches has a staging area ready.

### Metadata fallbacks

EXIF is parsed in-process (JPEG, TIFF-based formats, HEIF, PNG, WebP where
supported by `kamadak-exif`):

- camera: `Make` + `Model` combined with a space, missing values ignored,
  fallback `Unknown Camera` (then sanitized, e.g. `Unknown_Camera`);
- capture date: `DateTimeOriginal`, `DateTimeDigitized`, `DateTime`, then file
  modification time;
- files without usable EXIF never fail the scan.

Date folders use the camera's local calendar date from EXIF (timezone is not
stored in these tags) or the local date of the file modification time.

## MDE pipeline

```text
mde/metamodel/intake.toml (M2)  +  mde/models/sd-reader.intake (M1)
                         │
                         ▼
        tools/mde-gen: parse → conformance/semantic validation
                         │  model-to-text transformation
                         ▼
                  src/generated/*.rs (checked in)
                         │
                         ▼
                   sd-reader runtime
```

Commands (run from the repository root; paths default to this workspace):

```sh
cargo run -p mde-gen -- check      # validate M1 against M2
cargo run -p mde-gen -- generate   # regenerate src/generated
cargo run -p mde-gen -- verify     # byte-compare regenerated output with src/generated
```

`src/generated/` is deterministic output of `prettyplease` and is checked in,
so `cargo build` never needs to run the generator. Do not edit it by hand;
change the model (or generator) and regenerate. `verify` reports missing,
changed, or unexpected files.

| Generated module | Drives |
| --- | --- |
| `catalog.rs` | `MediaKind` enum, extension lookup, supported formats |
| `layout.rs` | `LayoutField` token table, formatters, default template |
| `policies.rs` | `ConflictPolicy`, `DeleteMode`, `DestinationRoot`, generated defaults, `ARCHIVE_DIR_NAME`, labels, cycle order |
| `metadata.rs` | `MetadataFacts`, generated camera-combination and date-priority resolvers |
| `workflow.rs` | `Phase`, `PhaseEvent`, transition table, `advance`, initial phase |

Hand-written modules cover mount discovery, EXIF extraction, template parsing,
conflict planning, the copy/verify engine, worker threads and the Ratatui UI.
See [`mde/README.md`](mde/README.md) for the metamodel and generation details.

## Diagrams

Five generated draw.io views cover system context, runtime components, the M2
metamodel, the M1 model, and the M0 verified-transfer pipeline. They are derived
from the models, runtime source, and curated source-anchored specs. PNG exports
of all five views are shown below.

### System context

![sd-reader in context](diagrams/exports/01-context.png)

### Runtime components

![sd-reader runtime components](diagrams/exports/02-components.png)

### M2 — Intake metamodel

![Intake metamodel](diagrams/exports/03-intake-metamodel.png)

### M1 — sd-reader Intake model

![sd-reader Intake model](diagrams/exports/04-sd-reader-model.png)

### M0 — Verified transfer pipeline

![Verified transfer pipeline](diagrams/exports/05-verified-transfer.png)

```sh
cargo run -p diagram-gen -- generate   # rebuild diagrams/data and diagrams/generated
cargo run -p diagram-gen -- verify     # drift gate
```

See [`diagrams/README.md`](diagrams/README.md) for the view catalogue, layout
rules, exclusions, and validation gates.

## Tests

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p mde-gen -- verify
cargo run -p diagram-gen -- verify
bash tools/install-test.sh               # hermetic installer test
```

- `tools/mde-gen/tests/pipeline.rs` covers parser/validator rejection cases,
  deterministic generation and a drift check against checked-in generated code
  (also run through `mde-gen verify`).
- Runtime tests cover discovery with injected candidate roots, EXIF parsing with
  a small checked-in JPEG fixture, layout validation/rendering, conflict
  planning, archive-aware skipping, `_archive` creation and failure reporting,
  atomic copying, mtime preservation, cancellation cleanup, delete safety, space
  checks, worker events, workflow transitions and TUI rendering with
  `TestBackend`.
- `tools/install-test.sh` runs a syntax check, fresh install, idempotent
  upgrade, and uninstall against temporary directories without touching user
  photos or services.
- `.github/workflows/ci.yml` runs code and diagram verification, clippy, tests,
  and the installer test on both `ubuntu-latest` and `macos-latest`.

## Limitations and out of scope

- Photos only; video files are not transferred. Raw formats are included in the
  media catalog, with metadata falling back to mtime/`Unknown Camera` when EXIF
  cannot be parsed.
- No thumbnails or image previews.
- No mounting, unmounting or ejecting; use the OS for that.
- No persistent settings file: CLI arguments and in-TUI choices apply to the
  current run. Defaults live in the M1 model.
- `_archive/` cleanup is manual. The app creates missing staging folders and
  skips identical files found in them, but never lists them for deletion or
  removes anything inside them.
- No transfer journal: interrupted runs are resumed safely by re-running, since
  completed identical files are skipped and temporary files are removed on
  normal cancellation or failure. A hard kill can leave a hidden
  `.sd-reader-*.part` file in a target folder; it is ignored by the app.
- No Linux file-system-specific or Windows support; Linux and macOS are the
  supported platforms.

## Repository layout

```text
Cargo.toml                     workspace: sd-reader + tools/mde-gen + tools/diagram-gen
install.sh                     one-command build, install, upgrade, and uninstall
diagrams/
  manifest.json                view catalogue and metadata
  specs/                       curated source-anchored semantic specs
  layout/                      coordinates and style roles keyed by semantic IDs
  data/                        generated semantic view data
  generated/                   generated draw.io files
  exports/                     PNG snapshots embedded in this README
  README.md                    diagram pipeline and validation gates
src/
  generated/                   checked-in model-generated Rust
  app.rs                       UI state, commands, generated workflow usage
  discover.rs                  Linux/macOS mounted card discovery
  metadata.rs                  EXIF facts + generated policy application
  layout.rs                    template parser/renderer/sanitizer
  plan.rs                      conflict-aware transfer planning
  transfer.rs                  atomic verified copy + deletion safety
  worker.rs                    background scan/transfer workers
  tui.rs                       terminal setup + event loop
  ui/mod.rs                    Ratatui screens and modals
  main.rs                      CLI entry point
mde/
  metamodel/intake.toml        M2 metamodel
  models/sd-reader.intake      M1 model
  README.md                    modeling and generation notes
tools/mde-gen/                 Rust MDE validator/generator/verify CLI
tools/diagram-gen/             deterministic draw.io generator/verify CLI
tools/install-test.sh          hermetic installer test suite
tests/fixtures/sony_exif.jpg   tiny EXIF fixture for tests
Makefile                       convenience targets
```
