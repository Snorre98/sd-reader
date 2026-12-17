# Intake MDE pipeline

This directory holds the models that drive `sd-reader`. The toolchain is a
self-contained Rust crate (`tools/mde-gen`); Eclipse/Xtext/EMF are not required.

## Model tower for this project

| Level | Artifact | Role |
| --- | --- | --- |
| M2 | `metamodel/intake.toml` | Defines the Intake language: concepts, attributes, multiplicities, enum tables, formatters and named constraints. |
| M1 | `models/sd-reader.intake` | Instance for this application: media kinds, metadata rules, layout, defaults and workflow. |
| M0 | Running `sd-reader` | Uses generated Rust modules and hand-written runtime services. |

Generated draw.io views of the M2 metamodel, M1 model, runtime components, and
M0 transfer pipeline live in [`../diagrams/README.md`](../diagrams/README.md).

The metamodel is data, not just documentation: `mde-gen` loads it to check
attribute presence, list cardinalities and enum values, and reads enum tables
(labels, descriptions, formatters, fact types) to generate code.

## M2 summary

Concepts:

- `IntakeModel` — root, package name, contains the sections below.
- `MediaKind` — a kind of supported image and its filename extensions.
- `MetadataPolicy` — camera-combination sources, separator, fallback and
  capture-date priority sources.
- `Layout` — named folder-layout template.
- `Defaults` — destination, default layout, conflict policy, delete mode and
  the staging folder name (`archive_dir`).
- `Workflow` — phases and transitions; contains `Transition` instances
  (event, one or more source phases, target phase).

Enums:

- `FactKind` — `make`, `model` (string facts); `date_time_original`,
  `create_date`, `modify_date`, `file_modified` (date facts).
- `ConflictPolicy` — `skip_identical`, `rename`, `skip`.
- `DeleteMode` — `keep`, `delete_after_verify`.
- `Destination` — `pictures`.
- `LayoutField` — `camera`, `year`, `month`, `day`, `date`, each with a
  formatter key consumed by the generator.

Structural conformance is generic (driven by M2 attributes, `item_enum`,
`min_items`, required flags and enum tables). Domain constraints that need
custom logic are listed per concept in the M2 `constraints` arrays and
implemented in `tools/mde-gen/src/validate.rs`:

- media kind names unique; extensions non-empty ASCII letters/digits and
  disjoint across kinds;
- camera sources must be string facts, date sources must be date facts, no
  duplicate facts, non-empty/safe separator and fallback;
- layout names unique; templates are relative, contain only known fields, safe
  literal characters and bounded depth/length;
- the default layout exists;
- `archive_dir` is one safe, portable folder component and is not reused as a
  literal component in any layout template;
- workflow phases are unique, initial phase exists, transitions reference
  declared phases, `(event, source)` is unique, at least one transition exists
  and every phase is reachable from the initial phase.

Both the MDE validator and the runtime template parser enforce the same
template rules. Generator drift is prevented by `mde-gen verify`, which is also
covered by an integration test.

## M1 concrete syntax

The textual syntax is parsed by `tools/mde-gen/src/parser.rs`:

```text
package <ident>;

media <ident> { extensions ["ext", ...] }

metadata {
  camera       combine  [fact, ...] separator "<str>" fallback "<str>";
  capture_date priority [fact, ...];
}

layout <ident> = "<template>";

defaults {
  destination <Destination>;
  layout <ident>;
  conflict_policy <ConflictPolicy>;
  delete_mode <DeleteMode>;
  archive_dir "<folder>";
}

workflow <ident> {
  initial <phase>;
  phase <phase>, ...;
  transition <event>: <phase> (| <phase>)* -> <phase>;
}
```

Comments are `//` to end of line. Blocks are order-independent at the top
level except for duplicate checks; the shipped model is kept in a readable
order. Events such as `ScanStarted`, `RescanStarted`, `SourceChoiceRequired`,
`SourceChosen`, `TransferConfirmed`, `PlanReady`, `TransferCompleted`,
`TransferFailed`, `TransferCancelled` and `ResultDismissed` model the exact
top-level phase changes the UI is allowed to perform.

### Shipped workflow

```mermaid
stateDiagram-v2
    [*] --> idle
    idle --> scanning: scan_started / source_chosen
    scanning --> idle: source_choice_required
    scanning --> review: scan_succeeded
    scanning --> failed: scan_failed
    review --> scanning: rescan_started
    completed --> scanning: rescan_started
    failed --> scanning: rescan_started
    review --> planning: transfer_confirmed
    planning --> copying: plan_ready
    planning --> completed: transfer_completed
    copying --> completed: transfer_completed
    planning --> failed: transfer_failed
    copying --> failed: transfer_failed
    planning --> review: transfer_cancelled
    copying --> review: transfer_cancelled
    completed --> review: result_dismissed
    failed --> review: result_dismissed
```

UI overlays (help, layout editor, confirmation dialogs, source picker) are
local presentation state and are deliberately not part of this workflow.

## Generation

`tools/mde-gen` is a library plus CLI. Its pipeline is:

1. Load and self-check the M2 TOML.
2. Lex/parse the M1 DSL into typed Rust structs.
3. Build concept instances and validate them against M2 enums, attributes,
   required fields and cardinalities.
4. Run the semantic constraints listed above.
5. Dispatch per model concept to code-generation functions using `quote` +
   `syn`, format deterministically with `prettyplease`, and return a map of
   generated files.
6. `generate` writes the files; `verify` compares regenerated content against
   the directory (missing, changed and unexpected files are reported).

| M1/M2 source | Generated item |
| --- | --- |
| `MediaKind` instances | `MediaKind` enum, `ALL`, `name`, `extensions`, `kind_for_extension`, `is_supported_extension` |
| `LayoutField` enum + default layout | `LayoutField`, token lookup, `format_field`, `LayoutInput`, `DEFAULT_TEMPLATE` |
| `ConflictPolicy`, `DeleteMode`, `Destination` enums + defaults | policy enums with labels/descriptions, `next()` cycles, `#[default]` variants, `DEFAULT_*` constants, `ARCHIVE_DIR_NAME` |
| `FactKind` enum + `MetadataPolicy` | `MetadataFacts`, `resolve_camera` (combine in order, normalize whitespace, fallback), `resolve_capture_date` (`.or` priority chain) |
| `Workflow` phases/transitions + initial | `Phase`, `PhaseEvent`, `advance`, `InvalidTransition`, `INITIAL_PHASE` |

The generated modules include unit tests (extension round-trips, field token
round-trips, metadata policy behaviour, every modeled workflow transition and
an undeclared transition rejection).

### Runtime boundary

Generated code never performs I/O. Hand-written modules interpret the
generated policy:

- `discover.rs` supplies card candidates;
- `metadata.rs` fills `MetadataFacts` from EXIF/mtime and calls the generated
  resolvers;
- `layout.rs` parses user templates against the generated `LayoutField` table
  and renders them through generated formatters;
- `plan.rs` consumes generated `ConflictPolicy`/`DeleteMode` values and
  `ARCHIVE_DIR_NAME`; it skips photos whose normal target is absent but whose
  content already exists in the leaf folder's `_archive` (never marking those
  sources for deletion);
- `transfer.rs` implements atomic BLAKE3-verified copies and source deletion,
  and ensures each leaf folder reached by a plan has its `_archive` directory;
- `app.rs` is only allowed to change `Phase` through generated `advance`.

## Commands

```sh
cargo run -p mde-gen -- check
cargo run -p mde-gen -- generate
cargo run -p mde-gen -- verify

# explicit paths work too
cargo run -p mde-gen -- verify \
  --metamodel mde/metamodel/intake.toml \
  --model mde/models/sd-reader.intake \
  --out src/generated
```

Errors are reported with stable codes such as `conformance/invalid-enum`,
`layout/invalid-template`, `metadata/camera-fact-not-string`,
`defaults/unknown-layout`, `defaults/invalid-archive-dir`,
`defaults/archive-dir-collides-with-layout`, `workflow/duplicate-transition`
and `workflow/unreachable-phase`. Parser errors include line and column.

When changing the model, regenerate and run:

```sh
cargo run -p mde-gen -- generate
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```
