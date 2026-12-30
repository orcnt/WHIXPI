# WHIXPI — GitHub Copilot Instructions Pointer

The canonical engineering, security, build, and testing rules for this repository live in
[`AGENTS.md`](../AGENTS.md).

Always follow [`AGENTS.md`](../AGENTS.md), [`CONTRIBUTING.md`](../CONTRIBUTING.md), and
[`AI_POLICY.md`](../AI_POLICY.md) — especially:
- Rust workspace lints (`unsafe_code`, `unwrap_used`, `expect_used`, `panic`, `todo`, `dbg_macro` = `deny`).
- Zero telemetry, zero listening ports (`stdio` only), and Privilege-Escalation Lock on `security.toml`.
- Frontend i18n discipline (zero raw UI string literals in `.svelte` files; update both `tr.ts` and `en.ts`).
- Desktop release builds require `npm run build` followed by `cargo build --release --manifest-path apps/whixpi-desktop/src-tauri/Cargo.toml --features custom-protocol`.
