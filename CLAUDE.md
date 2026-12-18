# shapes-detect

A Rust library that finds a panel's outline and holes on an image (a scan, photo or
drawing), in mm. It is extracted from Artwork Creator, which depends on it by git tag
(`shapes-detect = { git = ".../shapes-detect", tag = "vX.Y.Z" }`).

- **Extraction, not rewrite**: the detection (`src/detect.rs`) and its evaluation
  (`src/detect/evaluation.rs`) are moved code. Change them only to improve detection or fix
  a bug, never to restyle them.
- **Checks**: run `make check` (fmt, clippy, tests, all features) before finishing. The
  pre-commit hook (`make hooks`; by hand `make pre-commit`) also runs clippy for Windows
  and the coverage of new code, which must reach the SonarQube Cloud gate (80%).
- **Detection changes**: run `make evaluate` after one. It fails when a result is worse
  or better than recorded in `tests/fixtures/detect/baseline.json`; run
  `make evaluate BASELINE=update` only when the change improves the results, and review
  the diff of `baseline.json`.
- **Independent**: nothing here refers to the app, its paths or its types.
- **Releases** are tags `vX.Y.Z`, matching `version` in `Cargo.toml`.
- **U.S. English** in code, comments and docs. Doc comments are short declarative `///`
  lines saying what a thing is.
- **Git**: never commit, push or tag unless asked.
- **Secrets**: never read `.env` or `.envrc` files, in any folder.
