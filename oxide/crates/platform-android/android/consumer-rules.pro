# Rust resolves this class and these callback methods by their JVM names.
-keepnames class com.oxide.platform.AndroidSecureStorage
-keepclassmembers class com.oxide.platform.AndroidSecureStorage {
    void save(java.lang.String, byte[]);
    boolean saveIfAbsent(java.lang.String, byte[]);
    byte[] load(java.lang.String);
    void delete(java.lang.String);
    private static native void nativeInstall(com.oxide.platform.AndroidSecureStorage, java.lang.String);
}
