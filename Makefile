CARGO := cargo
MANIFEST := --manifest-path rust/Cargo.toml

.PHONY: help install test test-unit test-cov clean lint format check-all run

help:
	@echo "Available targets: install test test-unit test-cov lint format check-all run clean"

install:
	$(CARGO) install --locked --path rust

test:
	$(CARGO) test --locked $(MANIFEST)

test-unit:
	$(CARGO) test --locked $(MANIFEST) --lib

test-cov:
	scripts/coverage.sh 80

lint:
	$(CARGO) clippy --locked $(MANIFEST) --all-targets -- -D warnings

format:
	$(CARGO) fmt $(MANIFEST)

check-all: lint test
	$(CARGO) fmt $(MANIFEST) --check

clean:
	$(CARGO) clean $(MANIFEST)

run:
	$(CARGO) run --locked $(MANIFEST)
