//! Android platform adapters shared by Android hosts.

#![deny(unsafe_code)]

use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

pub use oxide_platform_api::secure_storage::{CallbackSecureStorage, SecureStorageCallbacks};

#[cfg(target_os = "android")]
mod jni_bridge;

/// JNI types used by [`export_secure_storage_jni`].
#[cfg(target_os = "android")]
#[doc(hidden)]
pub mod android_jni {
   pub use jni::{objects, JNIEnv};
}

/// Installs Android secure storage from the final host crate's JNI export.
#[cfg(target_os = "android")]
#[doc(hidden)]
pub fn install_android_secure_storage_jni(
   env: &mut android_jni::JNIEnv<'_>,
   storage: android_jni::objects::JObject<'_>,
   no_backup_files_dir: android_jni::objects::JString<'_>,
) -> Result<(), oxide_platform_api::PlatformError>
{
   jni_bridge::install_secure_storage_jni(env, storage, no_backup_files_dir)
}

/// Exports the secure-storage JNI symbol from the final Android host cdylib.
///
/// Invoke this once under `cfg(target_os = "android")` in the crate that builds
/// the final `cdylib`, not in an intermediate rlib. The host must depend on this
/// crate for Android targets.
#[macro_export]
macro_rules! export_secure_storage_jni {
   () => {
      #[allow(unsafe_code)]
      #[unsafe(no_mangle)]
      pub extern "system" fn Java_com_oxide_platform_AndroidSecureStorage_nativeInstall(
         mut env: $crate::android_jni::JNIEnv<'_>,
         _class: $crate::android_jni::objects::JClass<'_>,
         storage: $crate::android_jni::objects::JObject<'_>,
         no_backup_files_dir: $crate::android_jni::objects::JString<'_>,
      ) {
         if let Err(error) = $crate::install_android_secure_storage_jni(
            &mut env,
            storage,
            no_backup_files_dir,
         ) {
            let _ = env.throw_new("java/lang/IllegalStateException", error.to_string());
         }
      }
   };
}

/// The secure-storage adapter selected by an Android host after it installs its
/// Kotlin-backed callbacks.
pub type AndroidSecureStorage = CallbackSecureStorage;

fn no_backup_files_dir_cell() -> &'static RwLock<Option<PathBuf>>
{
   static NO_BACKUP_FILES_DIR: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();
   NO_BACKUP_FILES_DIR.get_or_init(|| RwLock::new(None))
}

fn no_backup_files_dir_write_guard() -> std::sync::RwLockWriteGuard<'static, Option<PathBuf>>
{
   no_backup_files_dir_cell().write().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn no_backup_files_dir_read_guard() -> std::sync::RwLockReadGuard<'static, Option<PathBuf>>
{
   no_backup_files_dir_cell().read().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Installs the callbacks supplied by the Android host's secure-storage bridge.
///
/// The host should create one `com.oxide.platform.AndroidSecureStorage` for the
/// application context, then bind its `save`, `load`, `delete`, and
/// `saveIfAbsent` methods here. The callback adapter keeps platform-specific
/// Android APIs out of Rust application code.
pub fn install_android_secure_storage_callbacks(callbacks: SecureStorageCallbacks)
{
   oxide_platform_api::secure_storage::register_secure_storage_callbacks(callbacks);
}

/// Records the application-private directory that Android excludes from backup.
///
/// An Android JNI host passes `Context.noBackupFilesDir.absolutePath` during
/// initialization. Product code can use [`no_backup_files_dir`] for encrypted
/// databases whose Keystore key deliberately cannot be restored from backup.
pub fn install_android_no_backup_files_dir(path: PathBuf)
{
   let mut guard = no_backup_files_dir_write_guard();
   *guard = Some(path);
}

/// Returns the Android application-private no-backup directory installed by the host.
#[must_use]
pub fn no_backup_files_dir() -> Option<PathBuf>
{
   no_backup_files_dir_read_guard().clone()
}

/// True when an Android host has installed secure-storage callbacks.
#[must_use]
pub fn has_android_secure_storage() -> bool
{
   oxide_platform_api::secure_storage::has_secure_storage_callbacks()
}
