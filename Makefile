# Shape-detect: build, check and measure the shape detection.
#
# Common targets:
#   make check        formatting, clippy and the tests (with all features), as CI runs them
#   make evaluate     measure shape detection on the test sheets (tests/fixtures/detect):
#                     print a summary (DETAILS=1: every shape found), and fail when a
#                     result is worse than recorded in baseline.json (make check does that
#                     too); BASELINE=update records the results after a change that
#                     improves them
#   make coverage     run the tests with coverage; fails when new code (since main) is
#                     covered below MIN percent (80, the Sonar gate)
#   make hooks        run fmt, clippy, tests and coverage before each git commit
#   make pre-commit   run those checks now: clippy for Linux and Windows, tests and
#                     coverage on Linux; ARGS=--linux or ARGS=--windows checks one target only
#   make dev-setup    install what those checks need (rustfmt, clippy, the Windows target
#                     for clippy, llvm-tools and cargo-llvm-cov) and the hooks

CARGO ?= cargo
LINUX := x86_64-unknown-linux-gnu
WINDOWS := x86_64-pc-windows-gnu

.PHONY: check evaluate coverage hooks pre-commit dev-setup

check:
	$(CARGO) fmt --check
	$(CARGO) clippy --all-targets --all-features -- -D warnings
	$(CARGO) test --all-features

# Shape detection on the test sheets: a summary (DETAILS=1: every shape of every sheet),
# then the check against the results recorded.
BASELINE ?=
DETAILS ?=
# cargo test's own lines, left out of what it prints.
TEST_NOISE := -e '^running ' -e '^\.*$$' -e '^test result'
evaluate:
	@out=$$(DETECT_REPORT=$(if $(DETAILS),full) $(CARGO) test -q --lib \
		detect::evaluation::detection_report -- --ignored --nocapture); \
		status=$$?; printf '%s\n' "$$out" | grep -v $(TEST_NOISE); exit $$status
	@out=$$(DETECT_BASELINE=$(BASELINE) $(CARGO) test -q --lib \
		detect::evaluation::detection_is_no_worse -- --nocapture 2>&1); \
		status=$$?; printf '%s\n' "$$out" | grep -v $(TEST_NOISE); exit $$status

# Coverage of new code, as the Sonar quality gate measures it (see scripts/coverage.sh).
MIN ?= 80
coverage:
	sh scripts/coverage.sh $(MIN)

# Git hooks are versioned in .githooks/; this points the local clone at them.
hooks:
	git config core.hooksPath .githooks

# The hook's checks, without committing. Options go through ARGS, e.g.
#   make pre-commit ARGS=--windows
pre-commit:
	sh .githooks/pre-commit $(ARGS)

dev-setup:
	$(MAKE) --no-print-directory hooks
	rustup component add rustfmt clippy llvm-tools-preview
	rustup target add $(LINUX) $(WINDOWS)
	$(CARGO) install cargo-llvm-cov --locked
