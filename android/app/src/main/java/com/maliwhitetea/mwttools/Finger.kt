package com.maliwhitetea.mwttools

import android.app.Activity
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricManager.Authenticators.BIOMETRIC_STRONG
import android.hardware.biometrics.BiometricPrompt
import android.os.CancellationSignal
import kotlinx.coroutines.suspendCancellableCoroutine
import java.security.Signature
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

/** The user closed the fingerprint question. */
class FingerCancelled : Exception()

/** Asks for a fingerprint, then signs. There is no way around it with the PIN. */
suspend fun Activity.signWithFinger(signature: Signature, title: String, message: ByteArray): ByteArray {
    val state = getSystemService(BiometricManager::class.java).canAuthenticate(BIOMETRIC_STRONG)
    if (state == BiometricManager.BIOMETRIC_ERROR_NONE_ENROLLED) throw LinkError("Önce telefonun ayarlarından parmak izi ekle.")
    return suspendCancellableCoroutine { cont ->
        val cancel = CancellationSignal()
        cont.invokeOnCancellation { cancel.cancel() }
        BiometricPrompt.Builder(this)
            .setTitle(title)
            .setAllowedAuthenticators(BIOMETRIC_STRONG)
            .setNegativeButton("Vazgeç", mainExecutor) { _, _ -> if (cont.isActive) cont.resumeWithException(FingerCancelled()) }
            .build()
            .authenticate(BiometricPrompt.CryptoObject(signature), cancel, mainExecutor, object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                    if (!cont.isActive) return
                    runCatching { result.cryptoObject.signature!!.run { update(message); sign() } }
                        .fold({ cont.resume(it) }, { cont.resumeWithException(it) })
                }

                override fun onAuthenticationError(code: Int, text: CharSequence) {
                    if (!cont.isActive) return
                    val closed = code == BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED || code == BiometricPrompt.BIOMETRIC_ERROR_CANCELED
                    cont.resumeWithException(if (closed) FingerCancelled() else LinkError(text.toString()))
                }
            })
    }
}
