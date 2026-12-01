# Vendored zmk-studio-api

- Origin: zmk-studio-api 0.6.1 from crates.io (https://github.com/srwi/zmk-studio-api, commit 7546c9d), Apache-2.0 (see LICENSE).
- Why: 0.6.1 keeps its transport private and does not know the custom RPC subsystem, so the app cannot send
  `toucan__studio` requests over the same BLE connection without a small extension.

## Differences from 0.6.1

1. `proto/zmk/custom.proto` and `proto/zmk/studio.proto` are cormoran/zmk-studio-messages @ 89b81d2
   (custom subsystem = tag 100 in Request / RequestResponse / Notification). `build.rs` compiles `custom.proto` too.
2. `src/client.rs`: `subsystem_matches` accepts `(Custom, Custom)`; new `list_custom_subsystems()` and
   `call_custom(index, payload)`. They use the existing `call()` (same request ids, resend, and meta-error handling).
3. Removed: Python bindings (`src/python.rs`, the `python` feature and the pyo3 dependency), examples, CI files.

Nothing else was changed. Both `studio/Cargo.toml` and `studio/app/Cargo.toml` select this copy with `[patch.crates-io]`.
