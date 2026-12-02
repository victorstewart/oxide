use oxide_platform_android::{
   has_android_secure_storage, install_android_no_backup_files_dir,
   install_android_secure_storage_callbacks, no_backup_files_dir, AndroidSecureStorage,
   SecureStorageCallbacks,
};
use oxide_platform_api::secure_storage::{
   clear_secure_storage_callbacks, save_secret_if_absent, SecureStorage,
};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};

#[derive(Default)]
struct NoopWake;

impl Wake for NoopWake
{
   fn wake(self: Arc<Self>) {}
}

fn poll_ready<F>(future: F) -> F::Output
where
   F: core::future::Future,
{
   let waker = Waker::from(Arc::new(NoopWake));
   let mut context = Context::from_waker(&waker);
   let mut future = core::pin::pin!(future);
   match future.as_mut().poll(&mut context) {
      Poll::Ready(value) => value,
      Poll::Pending => panic!("secure storage callback unexpectedly pending"),
   }
}

#[test]
fn android_secure_storage_uses_the_callback_adapter()
{
   let stored = Arc::new(Mutex::new(None));
   clear_secure_storage_callbacks();
   install_android_secure_storage_callbacks(SecureStorageCallbacks::new(
      {
         let stored = stored.clone();
         move |_key, value| {
            *stored.lock().expect("storage lock") = Some(value.to_vec());
            Ok(())
         }
      },
      {
         let stored = stored.clone();
         move |_key| Ok(stored.lock().expect("storage lock").clone())
      },
      {
         let stored = stored.clone();
         move |_key| {
            *stored.lock().expect("storage lock") = None;
            Ok(())
         }
      },
   ).with_save_if_absent({
      let stored = stored.clone();
      move |_key, value| {
         let mut guard = stored.lock().expect("storage lock");
         if guard.is_some() {
            Ok(false)
         } else {
            *guard = Some(value.to_vec());
            Ok(true)
         }
      }
   }));

   assert!(has_android_secure_storage());
   let storage: AndroidSecureStorage = Default::default();
   poll_ready(storage.save("token", b"value")).expect("save through Android adapter");
   assert_eq!(
      poll_ready(storage.load("token")).expect("load through Android adapter"),
      Some(b"value".to_vec())
   );
   poll_ready(storage.delete("token")).expect("delete through Android adapter");
   assert_eq!(poll_ready(storage.load("token")).expect("load after delete"), None);
   assert!(save_secret_if_absent("token", b"first").expect("insert missing token"));
   assert!(!save_secret_if_absent("token", b"second").expect("keep existing token"));
   assert_eq!(
      poll_ready(storage.load("token")).expect("load atomically stored token"),
      Some(b"first".to_vec())
   );
   clear_secure_storage_callbacks();
}

#[test]
fn android_no_backup_directory_is_available_to_the_host()
{
   let path = std::env::temp_dir().join("oxide-android-no-backup-files");
   install_android_no_backup_files_dir(path.clone());
   assert_eq!(no_backup_files_dir(), Some(path));
}
