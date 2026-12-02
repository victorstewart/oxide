use crate::{install_android_no_backup_files_dir, install_android_secure_storage_callbacks};
use jni::objects::{GlobalRef, JByteArray, JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};
use oxide_platform_api::secure_storage::SecureStorageCallbacks;
use oxide_platform_api::PlatformError;
use std::path::PathBuf;
use std::sync::Arc;

struct AndroidSecureStorageBridge {
   vm: Arc<JavaVM>,
   storage: GlobalRef,
}

impl AndroidSecureStorageBridge {
   fn save(&self, key: &str, data: &[u8]) -> Result<(), PlatformError>
   {
      self.with_env("save", |env| {
         let key = JObject::from(env.new_string(key)?);
         let data = JObject::from(env.byte_array_from_slice(data)?);
         env.call_method(
            self.storage.as_obj(),
            "save",
            "(Ljava/lang/String;[B)V",
            &[JValue::Object(&key), JValue::Object(&data)],
         )?;
         Ok(())
      })
   }

   fn save_if_absent(&self, key: &str, data: &[u8]) -> Result<bool, PlatformError>
   {
      self.with_env("saveIfAbsent", |env| {
         let key = JObject::from(env.new_string(key)?);
         let data = JObject::from(env.byte_array_from_slice(data)?);
         let value = env.call_method(
            self.storage.as_obj(),
            "saveIfAbsent",
            "(Ljava/lang/String;[B)Z",
            &[JValue::Object(&key), JValue::Object(&data)],
         )?;
         Ok(value.z()?)
      })
   }

   fn load(&self, key: &str) -> Result<Option<Vec<u8>>, PlatformError>
   {
      self.with_env("load", |env| {
         let key = JObject::from(env.new_string(key)?);
         let value = env.call_method(
            self.storage.as_obj(),
            "load",
            "(Ljava/lang/String;)[B",
            &[JValue::Object(&key)],
         )?.l()?;
         if value.is_null() {
            Ok(None)
         } else {
            Ok(Some(env.convert_byte_array(JByteArray::from(value))?))
         }
      })
   }

   fn delete(&self, key: &str) -> Result<(), PlatformError>
   {
      self.with_env("delete", |env| {
         let key = JObject::from(env.new_string(key)?);
         env.call_method(
            self.storage.as_obj(),
            "delete",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&key)],
         )?;
         Ok(())
      })
   }

   fn with_env<T>(
      &self,
      operation: &'static str,
      call: impl FnOnce(&mut JNIEnv<'_>) -> jni::errors::Result<T>,
   ) -> Result<T, PlatformError>
   {
      let mut env = self.vm.attach_current_thread_as_daemon().map_err(|error| {
         PlatformError::Unknown(format!("Android secure storage {operation} could not attach to the JVM: {error}"))
      })?;
      let result = env.with_local_frame(8, call);
      let exception_pending = env.exception_check().unwrap_or(true);
      if exception_pending {
         let _ = env.exception_clear();
         return Err(PlatformError::Unknown(format!(
            "Android secure storage {operation} is unavailable"
         )));
      }
      result.map_err(|error| {
         PlatformError::Unknown(format!("Android secure storage {operation} failed: {error}"))
      })
   }
}

pub fn install_secure_storage_jni(
   env: &mut JNIEnv<'_>,
   storage: JObject<'_>,
   no_backup_files_dir: JString<'_>,
) -> Result<(), PlatformError>
{
   let path = env.get_string(&no_backup_files_dir)
      .map_err(|_| PlatformError::Invalid("Android no-backup directory is invalid"))?
      .to_str()
      .map_err(|_| PlatformError::Invalid("Android no-backup directory is not UTF-8"))?
      .to_owned();
   let path = PathBuf::from(path);
   if !path.is_absolute() {
      return Err(PlatformError::Invalid("Android no-backup directory must be absolute"));
   }
   let bridge = Arc::new(AndroidSecureStorageBridge {
      vm: Arc::new(env.get_java_vm().map_err(|error| {
         PlatformError::Unknown(format!("could not obtain Android JVM: {error}"))
      })?),
      storage: env.new_global_ref(storage).map_err(|error| {
         PlatformError::Unknown(format!("could not retain Android secure storage: {error}"))
      })?,
   });

   install_android_no_backup_files_dir(path);
   install_android_secure_storage_callbacks(SecureStorageCallbacks::new(
      {
         let bridge = bridge.clone();
         move |key, data| bridge.save(key, data)
      },
      {
         let bridge = bridge.clone();
         move |key| bridge.load(key)
      },
      {
         let bridge = bridge.clone();
         move |key| bridge.delete(key)
      },
   ).with_save_if_absent(move |key, data| bridge.save_if_absent(key, data)));
   Ok(())
}
