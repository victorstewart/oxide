#![cfg(target_os = "android")]

oxide_platform_android::export_secure_storage_jni!();

#[test]
fn final_host_jni_export_macro_type_checks()
{
   assert!(true);
}
