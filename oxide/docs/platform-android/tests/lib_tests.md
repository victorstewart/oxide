# oxide-platform-android — `tests/lib_tests.rs`

The integration tests install in-memory callbacks, then exercise the
callback-backed Android storage adapter, including atomic insert-if-absent. They
also verify the host-installed Android no-backup directory is available to Rust.

Run with `cargo test -p oxide-platform-android`.
