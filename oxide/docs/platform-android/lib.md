# oxide-platform-android — `src/lib.rs`

This crate exposes Android's callback-backed `SecureStorage` adapter. At host
startup, invoke `oxide_platform_android::export_secure_storage_jni!()` once in
the final Android `cdylib` crate, load that native library, and call
`com.oxide.platform.AndroidSecureStorage.install(context)`. Its JNI entrypoint
retains the Kotlin store, installs `save`, `load`, `delete`, and `saveIfAbsent`
through `SecureStorageCallbacks`, and records the no-backup directory. Rust
application code then uses the ordinary `SecureStorage` API.

`no_backup_files_dir()` supplies the application-private, non-backed-up root to
product storage such as an encrypted SQLite database, whose Android Keystore
key must not be restored from backup. The final native Android host must depend
on `oxide-platform-android` so the macro's JNI types and install entry are
available. Defining the symbol in the final cdylib prevents intermediate rlib
linking or export stripping from hiding it.

When packaging the Kotlin source in an Android library or application, include
`android/consumer-rules.pro`. Rust resolves the class and four callbacks by JVM
name, and the rules preserve exactly those names through R8.

`cargo test -p oxide-platform-android` verifies the Rust adapter. The Kotlin
class requires compilation in an Android host Gradle module and device Keystore
verification.
