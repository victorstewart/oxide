package com.oxide.platform

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.charset.StandardCharsets
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.MessageDigest
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * App-private, Android Keystore-backed secure blobs for an Oxide host.
 *
 * Bind [save], [load], [delete], and [saveIfAbsent] to Rust's
 * `SecureStorageCallbacks`. A null [load] result means missing; all other
 * failures throw [UnavailableException]. [noBackupFilesDir] is exposed so the
 * native host can install the same directory as the root for encrypted SQLite.
 */
class AndroidSecureStorage(context: Context) {
    private val appContext = context.applicationContext

    val noBackupFilesDir: File
        get() = appContext.noBackupFilesDir

    fun save(key: String, value: ByteArray) {
        withEntryLock(key) { entry -> writeAtomically(entry, encrypt(key, value)) }
    }

    /** Returns true only when this call created the value. */
    fun saveIfAbsent(key: String, value: ByteArray): Boolean = withEntryLock(key) {
        if (it.exists()) false else {
            writeAtomically(it, encrypt(key, value))
            true
        }
    }

    /** Returns null only if no value exists for [key]. */
    fun load(key: String): ByteArray? = withEntryLock(key) {
        if (!it.exists()) null else decrypt(key, readFully(it))
    }

    /** Deleting a missing value is successful. */
    fun delete(key: String) {
        withEntryLock(key) {
            if (it.exists() && !it.delete()) throw unavailable("could not delete encrypted value")
            syncDirectory(it.parentFile ?: throw unavailable("secure storage directory is unavailable"))
        }
    }

    private fun <T> withEntryLock(key: String, operation: (File) -> T): T {
        val filename = filenameFor(key)
        val directory = storageDirectory()
        try {
            synchronized(PROCESS_LOCK) {
                RandomAccessFile(File(directory, "$filename.lock"), "rw").use { handle ->
                    handle.channel.lock().use { return operation(File(directory, "$filename.blob")) }
                }
            }
        } catch (exception: UnavailableException) {
            throw exception
        } catch (exception: Exception) {
            throw unavailable("could not lock encrypted value", exception)
        }
    }

    private fun storageDirectory(): File {
        val directory = File(noBackupFilesDir, STORAGE_DIRECTORY)
        if (!directory.exists() && !directory.mkdirs()) throw unavailable("could not create storage directory")
        if (!directory.isDirectory) throw unavailable("secure storage path is not a directory")
        return directory
    }

    private fun filenameFor(key: String): String = MessageDigest.getInstance("SHA-256")
        .digest(keyBytes(key))
        .joinToString("") { "%02x".format(it.toInt() and 0xff) }

    private fun encrypt(key: String, value: ByteArray): ByteArray = try {
        val cipher = Cipher.getInstance(AES_GCM)
        cipher.init(Cipher.ENCRYPT_MODE, encryptionKey(create = true))
        cipher.updateAAD(keyBytes(key))
        val nonce = cipher.iv
        if (nonce.size != NONCE_BYTES) throw unavailable("Android Keystore returned an invalid GCM nonce")
        val ciphertext = cipher.doFinal(value)
        ByteBuffer.allocate(1 + NONCE_BYTES + ciphertext.size)
            .put(FORMAT_VERSION).put(nonce).put(ciphertext).array()
    } catch (exception: UnavailableException) {
        throw exception
    } catch (exception: GeneralSecurityException) {
        throw unavailable("could not encrypt secure value", exception)
    }

    private fun decrypt(key: String, blob: ByteArray): ByteArray {
        if (blob.size < 1 + NONCE_BYTES + GCM_TAG_BYTES || blob[0] != FORMAT_VERSION) {
            throw unavailable("encrypted value has an unsupported format")
        }
        try {
            val cipher = Cipher.getInstance(AES_GCM)
            cipher.init(
                Cipher.DECRYPT_MODE,
                encryptionKey(create = false),
                GCMParameterSpec(GCM_TAG_BITS, blob.copyOfRange(1, 1 + NONCE_BYTES)),
            )
            cipher.updateAAD(keyBytes(key))
            return cipher.doFinal(blob, 1 + NONCE_BYTES, blob.size - 1 - NONCE_BYTES)
        } catch (exception: GeneralSecurityException) {
            throw unavailable("could not decrypt secure value", exception)
        }
    }

    private fun encryptionKey(create: Boolean): SecretKey = synchronized(KEY_LOCK) {
        val directory = storageDirectory()
        try {
            RandomAccessFile(File(directory, KEY_LOCK_FILE), "rw").use { handle ->
                handle.channel.lock().use {
                    val keyStore = KeyStore.getInstance(ANDROID_KEY_STORE).also { it.load(null) }
                    (keyStore.getKey(KEY_ALIAS, null) as? SecretKey) ?: run {
                        if (!create) throw unavailable("Android Keystore key is unavailable")
                        KeyGenerator
                            .getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEY_STORE)
                            .also {
                                it.init(
                                    KeyGenParameterSpec.Builder(KEY_ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                                        .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                                        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                                        .setKeySize(256)
                                        .build(),
                                )
                            }
                            .generateKey()
                    }
                }
            }
        } catch (exception: GeneralSecurityException) {
            throw unavailable("Android Keystore is unavailable", exception)
        } catch (exception: IOException) {
            throw unavailable("Android Keystore is unavailable", exception)
        }
    }

    private fun writeAtomically(destination: File, value: ByteArray) {
        val temporary = File.createTempFile("${destination.name}.", ".tmp", destination.parentFile)
        try {
            FileOutputStream(temporary).use { output -> output.write(value); output.fd.sync() }
            Os.rename(temporary.absolutePath, destination.absolutePath)
            syncDirectory(destination.parentFile ?: throw unavailable("secure storage directory is unavailable"))
        } catch (exception: IOException) {
            throw unavailable("could not write encrypted value", exception)
        } catch (exception: ErrnoException) {
            throw unavailable("could not write encrypted value", exception)
        } finally {
            if (temporary.exists()) temporary.delete()
        }
    }

    private fun readFully(source: File): ByteArray = try {
        source.readBytes()
    } catch (exception: IOException) {
        throw unavailable("could not read encrypted value", exception)
    }

    private fun keyBytes(key: String): ByteArray {
        if (key.isEmpty()) throw unavailable("secure storage key is empty")
        return key.toByteArray(StandardCharsets.UTF_8)
    }

    class UnavailableException internal constructor(message: String, cause: Throwable? = null) :
        IllegalStateException(message, cause)

    private fun unavailable(message: String, cause: Throwable? = null) = UnavailableException(message, cause)

    private fun syncDirectory(directory: File) {
        try {
            val descriptor = Os.open(directory.absolutePath, OsConstants.O_RDONLY, 0)
            try {
                Os.fsync(descriptor)
            } finally {
                Os.close(descriptor)
            }
        } catch (exception: ErrnoException) {
            if (exception.errno != OsConstants.EINVAL) {
                throw unavailable("could not sync secure storage directory", exception)
            }
        }
    }

    companion object {
        /**
         * Creates the shared store and installs its Rust JNI callbacks.
         *
         * The application's native library must be loaded before this call.
         */
        @JvmStatic
        fun install(context: Context): AndroidSecureStorage {
            val storage = AndroidSecureStorage(context)
            nativeInstall(storage, storage.noBackupFilesDir.absolutePath)
            return storage
        }

        @JvmStatic
        private external fun nativeInstall(storage: AndroidSecureStorage, noBackupFilesDir: String)

        val PROCESS_LOCK = Any()
        val KEY_LOCK = Any()
        const val ANDROID_KEY_STORE = "AndroidKeyStore"
        const val KEY_ALIAS = "com.oxide.platform.secure-storage.v1"
        const val KEY_LOCK_FILE = ".keystore.lock"
        const val STORAGE_DIRECTORY = "oxide-secure-storage/v1"
        const val AES_GCM = "AES/GCM/NoPadding"
        const val FORMAT_VERSION: Byte = 1
        const val NONCE_BYTES = 12
        const val GCM_TAG_BYTES = 16
        const val GCM_TAG_BITS = GCM_TAG_BYTES * 8
    }
}
