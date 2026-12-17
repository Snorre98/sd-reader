# sd-reader diagrams

Generated draw.io views at five abstraction levels. Canonical sources are the
Intake M2/M1 models, the runtime source, and the project documentation. Diagrams
are derived communication artifacts, never the semantic source of truth.

## Views

| File | Level | Question | Primary sources |
| --- | --- | --- | --- |
| [`generated/01-context.drawio`](generated/01-context.drawio) | System context | Who and what does sd-reader exchange data with, and what stays outside its responsibility? | `README.md`, `src/discover.rs`, `src/plan.rs`, `src/transfer.rs` |
| [`generated/02-components.drawio`](generated/02-components.drawio) | Component (as built) | How do the runtime modules and generated Intake policy collaborate to scan, plan, and transfer? | `src/`, `mde/README.md` |
| [`generated/03-intake-metamodel.drawio`](generated/03-intake-metamodel.drawio) | M2 | What vocabulary and structure define the Intake modeling language? | `mde/metamodel/intake.toml` |
| [`generated/04-sd-reader-model.drawio`](generated/04-sd-reader-model.drawio) | M1 | What concrete intake policy does the sd-reader instance configure? | `mde/models/sd-reader.intake` |
| [`generated/05-verified-transfer.drawio`](generated/05-verified-transfer.drawio) | M0 (runtime behaviour) | How does a confirmed transfer preserve data safety from card to Pictures? | `src/app.rs`, `src/worker.rs`, `src/plan.rs`, `src/transfer.rs` |

All views are generated from checked-in inputs; there are no hand-edited draw.io
files. Each page carries a visible generator/source footer. Checked-in PNG
snapshots live in `exports/` and are embedded in the root `README.md`; regenerate
them from the `.drawio` files with the draw.io Desktop export command (or
`drawio.py export`). PNG snapshots are visual documentation, not part of the
drift gate.

## Pipeline and layout

```text
mde/metamodel + mde/models + diagrams/specs/  ->  diagrams/data/*.json
diagrams/layout/*.json                         ->  diagrams/generated/*.drawio
```

- `manifest.json` declares each view's question, level, extractor, canonical
  sources, view data, layout, and output.
- M2 and M1 views are extracted directly from the validated Intake models.
- Context, component, and transfer-pipeline views use curated semantic specs in
  `specs/`. Every node and edge carries a source reference; anchors are checked
  against the cited file. The component view must cover every runtime module
  under `src/` or list it in `excluded`.
- `data/` contains generated semantic view data: stable IDs, labels, details,
  edges, exclusions, and source references. It contains no coordinates.
- `layout/` contains coordinates, sizes, style roles, and optional waypoints
  keyed by semantic IDs. Waypoints use the coordinate system of the edge's
  parent (relative to the common container for same-container edges, page
  coordinates otherwise).
- `generated/` contains deterministic, uncompressed draw.io XML.

Known projections and exclusions are recorded in each view's `excluded` list
and `notes` in `data/`. The workflow transition graph is not duplicated in the
M1 overview; its canonical presentation remains in `mde/README.md`.

## Regenerate and validate

```sh
cargo run -p diagram-gen -- generate   # write data/ and generated/
cargo run -p diagram-gen -- verify     # byte-compare regeneration (drift gate)
make diagrams-verify                   # same via Makefile
```

`make ci` includes `diagrams-verify`.

Validation gates:

- **Semantic:** model validation, source-anchor resolution, module coverage,
  stable IDs, layout/semantic key matching, exclusions.
- **Structural:** `drawio.py check --strict --xsd` on generated files during
  authoring; generator unit tests cover determinism and required structure.
- **Visual:** PNG exports reviewed for clipping, collisions, and routing. The
  reviewed exports are not committed.
- **Drift:** `diagram-gen verify` fails on missing, changed, or unexpected files
  under `diagrams/data/` and `diagrams/generated/`.

## Tooling scope

The repository follows the authority hierarchy and validation gates from the
model-derived-diagrams principles. Archi/ArchiMate is not used because these are
technical views of a local Rust application, and `diagram-model-tooling` is not
vendored as a submodule because no Archi model or jArchi script is shipped here.
