.PHONY: build run test clippy mde-check mde-generate mde-verify ci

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

ci: mde-verify clippy test
