#import <Foundation/Foundation.h>
#import <Security/Security.h>
#import <TargetConditionals.h>
#import <stdint.h>
#import <stdlib.h>
#import <string.h>

static NSString *oxide_secure_storage_service(void)
{
#if defined(OXIDE_PLATFORM_APPLE_USE_BUNDLE_SERVICE)
   NSString *bundle_identifier = NSBundle.mainBundle.bundleIdentifier;
   if (bundle_identifier.length > 0)
   {
      return bundle_identifier;
   }
   // Keep the Nametag host's historical fallback for an identifier-less bundle.
   return @"oxide.secure_storage";
#else
   return @"com.oxide.secure-storage";
#endif
}

static id oxide_secure_storage_account(const uint8_t *key_ptr, size_t key_len)
{
#if defined(OXIDE_PLATFORM_APPLE_USE_BUNDLE_SERVICE)
   // Nametag historically used the UTF-8 key itself as kSecAttrAccount. Keep
   // that type and reject malformed input instead of creating an unfindable
   // binary-account item in the same bundle service.
   return [[NSString alloc] initWithBytes:key_ptr
                                   length:key_len
                                 encoding:NSUTF8StringEncoding];
#else
   // Preserve the binary-account keyspace used by existing Oxide and macOS
   // consumers of the shared default service.
   return [NSData dataWithBytes:key_ptr length:key_len];
#endif
}

static NSMutableDictionary *oxide_secure_storage_query(id account)
{
   return [@{
      (__bridge id)kSecClass : (__bridge id)kSecClassGenericPassword,
      (__bridge id)kSecAttrService : oxide_secure_storage_service(),
      (__bridge id)kSecAttrAccount : account,
   } mutableCopy];
}

static void oxide_secure_storage_set_accessibility(NSMutableDictionary *attributes,
                                                   BOOL migratable)
{
#if TARGET_OS_IPHONE
   // Available after the first device unlock, including background execution,
   // with callers selecting whether backup and device-to-device migration apply.
   attributes[(__bridge id)kSecAttrAccessible] =
       migratable ? (__bridge id)kSecAttrAccessibleAfterFirstUnlock :
                    (__bridge id)kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly;
#else
   (void)attributes;
#endif
}

int32_t oxide_secure_storage_save(const uint8_t *key_ptr,
                                  size_t key_len,
                                  const uint8_t *data_ptr,
                                  size_t data_len)
{
   if (key_ptr == NULL || key_len == 0 || (data_ptr == NULL && data_len > 0))
   {
      return (int32_t)errSecParam;
   }

   id account = oxide_secure_storage_account(key_ptr, key_len);
   if (account == nil)
   {
      return (int32_t)errSecParam;
   }
   NSData *payload = data_len == 0 ? [NSData data] : [NSData dataWithBytes:data_ptr length:data_len];
   NSMutableDictionary *query = oxide_secure_storage_query(account);
   NSMutableDictionary *attributes = [@{
      (__bridge id)kSecValueData : payload,
   } mutableCopy];
   oxide_secure_storage_set_accessibility(attributes, NO);
   OSStatus status = SecItemUpdate((__bridge CFDictionaryRef)query,
                                   (__bridge CFDictionaryRef)attributes);
   if (status == errSecItemNotFound)
   {
      [query addEntriesFromDictionary:attributes];
      status = SecItemAdd((__bridge CFDictionaryRef)query, NULL);
      if (status == errSecDuplicateItem)
      {
         // A concurrent writer added the item after our update observed it as
         // absent. Retry the update so save retains its overwrite contract.
         status = SecItemUpdate((__bridge CFDictionaryRef)oxide_secure_storage_query(account),
                                (__bridge CFDictionaryRef)attributes);
      }
   }
   return status == errSecSuccess ? 0 : (int32_t)status;
}

static int32_t oxide_secure_storage_save_if_absent_with_accessibility(
    const uint8_t *key_ptr,
    size_t key_len,
    const uint8_t *data_ptr,
    size_t data_len,
    BOOL migratable)
{
   if (key_ptr == NULL || key_len == 0 || (data_ptr == NULL && data_len > 0))
   {
      return (int32_t)errSecParam;
   }

   id account = oxide_secure_storage_account(key_ptr, key_len);
   if (account == nil)
   {
      return (int32_t)errSecParam;
   }
   NSData *payload = data_len == 0 ? [NSData data] : [NSData dataWithBytes:data_ptr length:data_len];
   NSMutableDictionary *query = oxide_secure_storage_query(account);
   query[(__bridge id)kSecValueData] = payload;
   oxide_secure_storage_set_accessibility(query, migratable);
   OSStatus status = SecItemAdd((__bridge CFDictionaryRef)query, NULL);
   if (status == errSecDuplicateItem)
   {
      return 1;
   }
   return status == errSecSuccess ? 0 : (int32_t)status;
}

int32_t oxide_secure_storage_save_if_absent(const uint8_t *key_ptr,
                                            size_t key_len,
                                            const uint8_t *data_ptr,
                                            size_t data_len)
{
   return oxide_secure_storage_save_if_absent_with_accessibility(
       key_ptr, key_len, data_ptr, data_len, NO);
}

int32_t oxide_secure_storage_save_migratable_if_absent(const uint8_t *key_ptr,
                                                        size_t key_len,
                                                        const uint8_t *data_ptr,
                                                        size_t data_len)
{
   return oxide_secure_storage_save_if_absent_with_accessibility(
       key_ptr, key_len, data_ptr, data_len, YES);
}

int32_t oxide_secure_storage_load(const uint8_t *key_ptr,
                                  size_t key_len,
                                  const uint8_t **out_data_ptr,
                                  size_t *out_data_len)
{
   if (out_data_ptr != NULL)
   {
      *out_data_ptr = NULL;
   }
   if (out_data_len != NULL)
   {
      *out_data_len = 0;
   }
   if (key_ptr == NULL || key_len == 0 || out_data_ptr == NULL || out_data_len == NULL)
   {
      return (int32_t)errSecParam;
   }

   id account = oxide_secure_storage_account(key_ptr, key_len);
   if (account == nil)
   {
      return (int32_t)errSecParam;
   }
   NSMutableDictionary *query = oxide_secure_storage_query(account);
   query[(__bridge id)kSecReturnData] = @YES;
   query[(__bridge id)kSecMatchLimit] = (__bridge id)kSecMatchLimitOne;
   CFTypeRef result = NULL;
   OSStatus status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &result);
   if (status == errSecItemNotFound)
   {
      return 1;
   }
   if (status != errSecSuccess)
   {
      return (int32_t)status;
   }
   if (result == NULL)
   {
      return (int32_t)errSecInternalComponent;
   }

   NSData *data = CFBridgingRelease(result);
   if (![data isKindOfClass:NSData.class])
   {
      return (int32_t)errSecInternalComponent;
   }
   if (data.length == 0)
   {
      return 0;
   }

   uint8_t *copy = (uint8_t *)malloc(data.length);
   if (copy == NULL)
   {
      return (int32_t)errSecAllocate;
   }
   memcpy(copy, data.bytes, data.length);
   *out_data_ptr = copy;
   *out_data_len = (size_t)data.length;
   return 0;
}

int32_t oxide_secure_storage_delete(const uint8_t *key_ptr, size_t key_len)
{
   if (key_ptr == NULL || key_len == 0)
   {
      return (int32_t)errSecParam;
   }

   id account = oxide_secure_storage_account(key_ptr, key_len);
   if (account == nil)
   {
      return (int32_t)errSecParam;
   }
   NSMutableDictionary *query = oxide_secure_storage_query(account);
   OSStatus status = SecItemDelete((__bridge CFDictionaryRef)query);
   if (status == errSecItemNotFound)
   {
      return 1;
   }
   return status == errSecSuccess ? 0 : (int32_t)status;
}

void oxide_secure_storage_free_data(const uint8_t *data_ptr, size_t data_len)
{
   (void)data_len;
   if (data_ptr != NULL)
   {
      free((void *)data_ptr);
   }
}
