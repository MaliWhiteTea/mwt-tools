package com.maliwhitetea.mwttools

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier

/** "Bilgisayara gönder" in the Share menu of other apps. */
class ShareActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val uris: List<Uri> = when (intent.action) {
            Intent.ACTION_SEND -> listOfNotNull(intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java))
            Intent.ACTION_SEND_MULTIPLE -> intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
            else -> emptyList()
        }
        Link.start()
        setContent {
            AppTheme {
                val computers by Link.computers.collectAsState()
                val transfer by Link.transfer.collectAsState()
                val error by Link.error.collectAsState()
                // Turning the phone must not send everything again.
                var sent by remember { mutableStateOf(savedInstanceState != null) }
                fun send(to: Computer) {
                    sent = true
                    Link.send(to.id, uris)
                }
                LaunchedEffect(computers) {
                    if (!sent && uris.isNotEmpty()) computers?.singleOrNull()?.let(::send)
                }
                val list = computers
                when {
                    sent -> {
                        TransferCard(transfer) { Link.transfer.value = null; finish() }
                        if (transfer is Transfer.Running) {
                            // Leaving is fine: the copy goes on in the background.
                        } else if (transfer == null) LaunchedEffect(Unit) { finish() }
                    }
                    uris.isEmpty() -> Note("Yalnızca dosyalar gönderilebilir. Metin ve bağlantı paylaşımı henüz yok.")
                    error != null -> Note(error!!)
                    list == null -> Panel { Text("Açılıyor…") }
                    list.isEmpty() -> Note("Önce MWT Tools'u açıp bilgisayarını eşle.")
                    else -> Panel {
                        Text("Hangi bilgisayara?", style = MaterialTheme.typography.titleMedium)
                        list.forEach { Button(onClick = { send(it) }, Modifier.fillMaxWidth()) { Text(it.name) } }
                    }
                }
            }
        }
    }

    @androidx.compose.runtime.Composable
    private fun Note(text: String) = Panel {
        Text(text)
        TextButton(onClick = ::finish) { Text("Kapat") }
    }
}
