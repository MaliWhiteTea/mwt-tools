package com.maliwhitetea.mwttools

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import java.io.File
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey
import java.security.SecureRandom
import java.security.Signature
import java.security.spec.ECGenParameterSpec
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** Both keys are guarded by the phone's secure hardware and cannot be copied out of it. */
object Keys {
    private const val FINGER = "finger"
    private const val DEVICE = "device"
    private val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    class FingerChanged : Exception("Telefona yeni parmak izi eklenmiş ya da parmak izleri silinmiş. Güvenlik için bilgisayarı yeniden eşlemen gerekiyor.")

    /**
     * Signs only after a fingerprint. The PIN is not accepted, and Android
     * destroys the key when a fingerprint is added: someone who knows the PIN
     * could otherwise add their own finger.
     */
    fun fingerSignature(): Signature = try {
        Signature.getInstance("SHA256withECDSA").apply { initSign(store.getKey(FINGER, null) as PrivateKey? ?: throw FingerChanged()) }
    } catch (_: KeyPermanentlyInvalidatedException) {
        throw FingerChanged()
    }

    /** For pairing. Keeps a working key, because other computers may know it. */
    fun fingerSignatureForPairing(): Signature = try {
        fingerSignature()
    } catch (_: FingerChanged) {
        KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, "AndroidKeyStore").apply {
            initialize(
                KeyGenParameterSpec.Builder(FINGER, KeyProperties.PURPOSE_SIGN)
                    .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
                    .setDigests(KeyProperties.DIGEST_SHA256)
                    .setUserAuthenticationRequired(true)
                    .setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
                    .setInvalidatedByBiometricEnrollment(true)
                    .build()
            )
        }.generateKeyPair()
        fingerSignature()
    }

    /** The public key as an uncompressed point: the last 65 bytes of its usual form. */
    fun fingerPublic(): ByteArray = store.getCertificate(FINGER).publicKey.encoded.takeLast(65).toByteArray()

    /** This phone's identity. It is stored encrypted and must work while the phone is locked. */
    fun deviceSecret(context: Context): ByteArray {
        val file = File(context.filesDir, "device.key")
        if (file.exists()) {
            val bytes = file.readBytes()
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, wrapKey(), GCMParameterSpec(128, bytes, 0, 12))
            return cipher.doFinal(bytes, 12, bytes.size - 12)
        }
        val secret = ByteArray(32).also(SecureRandom()::nextBytes)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, wrapKey()) }
        val temp = File(context.filesDir, "device.key.tmp")
        temp.writeBytes(cipher.iv + cipher.doFinal(secret))
        check(temp.renameTo(file))
        return secret
    }

    private fun wrapKey(): SecretKey = store.getKey(DEVICE, null) as SecretKey?
        ?: KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").apply {
            init(
                KeyGenParameterSpec.Builder(DEVICE, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .build()
            )
        }.generateKey()
}
