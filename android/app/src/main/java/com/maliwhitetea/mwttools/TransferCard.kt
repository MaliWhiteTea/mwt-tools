package com.maliwhitetea.mwttools

import android.text.format.Formatter
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@Composable
fun Panel(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) = Card(
    modifier.fillMaxWidth(),
    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
) {
    Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) { content() }
}

@Composable
fun formatSize(bytes: Long): String = Formatter.formatShortFileSize(LocalContext.current, bytes)

/** Progress, question or result of the one transfer. */
@Composable
fun TransferCard(transfer: Transfer?, onClose: () -> Unit) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    when (transfer) {
        null -> {}
        is Transfer.Running -> Panel {
            Text(if (transfer.toComputer) "Bilgisayara gönderiliyor" else "Telefona indiriliyor")
            if (transfer.total > 0) {
                LinearProgressIndicator({ transfer.done.toFloat() / transfer.total }, Modifier.fillMaxWidth())
            } else {
                LinearProgressIndicator(Modifier.fillMaxWidth())
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    if (transfer.total > 0) "${formatSize(transfer.done)} / ${formatSize(transfer.total)} · ${transfer.file}" else "Bağlanıyor…",
                    Modifier.weight(1f), color = muted, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.bodySmall,
                )
                TextButton(onClick = { Link.cancel() }) { Text("İptal") }
            }
        }
        is Transfer.Ask -> Panel {
            Text("Mobil veri kullanılsın mı?", style = MaterialTheme.typography.titleMedium)
            Text("Bilgisayar aynı ağda değil. Bu aktarım yaklaşık ${formatSize(transfer.bytes)} mobil veri harcar.", color = muted)
            Row(Modifier.fillMaxWidth(), Arrangement.End) {
                TextButton(onClick = transfer.drop) { Text("Vazgeç") }
                Button(onClick = transfer.retry) { Text("Devam et") }
            }
        }
        is Transfer.Done -> Result(transfer.message, transfer.errors, false, onClose)
        is Transfer.Failed -> Result(transfer.message, emptyList(), true, onClose)
    }
}

@Composable
private fun Result(message: String, errors: List<String>, failed: Boolean, onClose: () -> Unit) = Panel {
    val red = MaterialTheme.colorScheme.error
    Text(message, color = if (failed) red else MaterialTheme.colorScheme.onSurface)
    if (errors.isNotEmpty()) {
        Text("Aktarılamayanlar:\n" + errors.take(5).joinToString("\n"), color = red, style = MaterialTheme.typography.bodySmall)
    }
    TextButton(onClick = onClose, Modifier.align(Alignment.End)) { Text("Tamam") }
}
