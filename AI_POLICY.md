# AI-Assisted Development Policy (`AI_POLICY.md`)

WHIXPI is transparently engineered with AI coding assistants under strict human architectural
control and automated verification.

## Core Principles
1. **Disclosure Required:** Contributors using AI tools to author pull requests must disclose
   the tool and scope in the PR description.
2. **Human Ownership & Understanding:** Every line submitted must be understood and defended by
   the human contributor. Unreviewed "vibe-coded" dumps are rejected.
3. **Zero-Tolerance Automated Gates:** Every PR must pass:
   - `cargo clippy --workspace --all-targets -- -D warnings` (with `unwrap_used`, `expect_used`,
     `panic`, `todo`, `dbg_macro`, `unsafe_code` set to `deny`),
   - `cargo test --workspace` (including `proptest` PII redaction leak tests and DMM `schema 1.0` tests),
   - `cargo deny check` (MIT-compatible license verification & RustSec audit),
   - Verified `crates.io` dependencies only (zero invented/typosquatted crates).
4. **Clean-Room Licensing:** AI tools must never reproduce GPL/AGPL or proprietary code.
   All source code in this repository is strictly MIT-licensed.
