.PHONY: build run test clippy mde-check mde-generate mde-verify diagrams-generate diagrams-verify install install-test ci

build:
	cargo build

run:
	cargo run --release

test:
	cargo test --workspace

clippy:
	cargo clippy --workspace --all-targets -- -D warnings

mde-check:
	cargo run -p mde-gen -- check

mde-generate:
	cargo run -p mde-gen -- generate

mde-verify:
	cargo run -p mde-gen -- verify

diagrams-generate:
	cargo run -p diagram-gen -- generate

diagrams-verify:
	cargo run -p diagram-gen -- verify

install:
	./install.sh

install-test:
	bash tools/install-test.sh

ci: mde-verify diagrams-verify clippy test
