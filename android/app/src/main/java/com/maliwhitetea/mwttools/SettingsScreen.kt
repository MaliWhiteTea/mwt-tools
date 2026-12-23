package com.maliwhitetea.mwttools

import android.content.Context
import android.content.Intent
import android.os.Environment
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.core.net.toUri
import java.io.File

@Composable
fun SettingsScreen(computers: List<Computer>, onUnpair: (Computer) -> Unit, onClose: () -> Unit) {
    val context = LocalContext.current
    val settings by Settings.current.collectAsState()
    fun save(new: Settings) = Settings.save(context, new)

    Column(
        Modifier.safeDrawingPadding().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = onClose) { Text("‹ Geri") }
            Text("Ayarlar", style = MaterialTheme.typography.titleLarge)
        }
        InboxSetting(context, settings, ::save)
        Setting("Mobil veride sor", "Cihazlar aynı ağda değilken, bundan büyük aktarımlardan önce sorulur.") {
            Choices(Settings.LIMITS, settings.askAbove) { save(settings.copy(askAbove = it)) }
        }
        Setting("Görünüm") { Choices(Theme.entries.map { it to it.title }, settings.theme) { save(settings.copy(theme = it)) } }
        Panel {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("Dosya gelince haber ver", style = MaterialTheme.typography.titleMedium)
                    Muted("Bağlantının açık olduğunu gösteren sessiz bildirim Android'in şartıdır, o kalır.")
                }
                Switch(settings.notify, { save(settings.copy(notify = it)) })
            }
        }
        NameSetting(settings, ::save)
        if (computers.isNotEmpty()) Setting("Eşli bilgisayarlar") {
            computers.forEach { computer -> PairedComputer(computer) { onUnpair(computer) } }
        }
        UpdateSetting(settings, ::save)
    }
}

@Composable
private fun InboxSetting(context: Context, settings: Settings, save: (Settings) -> Unit) {
    var error by remember { mutableStateOf<String?>(null) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { tree ->
        if (tree == null) return@rememberLauncherForActivityResult
        val path = Settings.pathOf(tree)
        error = when {
            path == null || !File(path).isDirectory -> "Bu klasör kullanılamıyor. Telefonun kendi depolamasından bir klasör seç."
            !Environment.isExternalStorageManager() || !File(path).canWrite() ->
                "Bu klasöre yazmak için önce ana ekrandaki Tüm dosyalara erişim iznini ver."
            else -> null
        }
        if (error == null) save(settings.copy(inbox = path!!))
    }
    Setting("Gelen dosyaların klasörü", "Bilgisayardan indirdiklerin buraya yazılır.") {
        Text(Settings.shown(settings.inbox))
        error?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
        Row {
            TextButton(onClick = { pick.launch(null) }) { Text("Değiştir") }
            if (settings.inbox != Settings.defaultInbox) {
                TextButton(onClick = { error = null; save(settings.copy(inbox = Settings.defaultInbox)) }) { Text("Varsayılana dön") }
            }
        }
    }
}

@Composable
private fun UpdateSetting(settings: Settings, save: (Settings) -> Unit) = Panel {
    val context = LocalContext.current
    val update by Updates.found.collectAsState()
    val message by Updates.message.collectAsState()
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text("Kendiliğinden güncelle", style = MaterialTheme.typography.titleMedium)
            Muted("Yeni sürüm Wi-Fi'de indirilir. Mobil veride önce sorulur.")
        }
        Switch(settings.update, { save(settings.copy(update = it)) })
    }
    if (settings.update && !Updates.mayInstall()) {
        Muted("Her seferinde sormadan kurabilmesi için bir kez izin ver: Bu kaynaktan izin ver.")
        TextButton(onClick = {
            val page = Intent(android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, "package:${context.packageName}".toUri())
            runCatching { context.startActivity(page) }
        }) { Text("İzin ver") }
    }
    val new = update
    val done = new?.done
    when {
        new == null -> TextButton(onClick = { Updates.check() }) { Text("Güncelleme denetle") }
        done != null -> {
            Text("${new.version} indiriliyor")
            LinearProgressIndicator({ done.toFloat() / new.size }, Modifier.fillMaxWidth())
        }
        new.file != null -> Button(onClick = { Updates.install() }, Modifier.fillMaxWidth()) { Text("${new.version} sürümünü kur") }
        else -> Button(onClick = { Updates.download() }, Modifier.fillMaxWidth()) { Text("${new.version} sürümünü indir (${formatSize(new.size)})") }
    }
    message?.let { Muted(it) }
    Muted("MWT Tools ${remember { Updates.current }}")
}

@Composable
private fun NameSetting(settings: Settings, save: (Settings) -> Unit) {
    var name by remember { mutableStateOf(settings.name) }
    val valid = name.trim().isNotEmpty() && name.trim() != settings.name
    Setting("Telefonun adı", "Bilgisayarda bu adla görünür.") {
        OutlinedTextField(name, { name = it.take(40).replace("\n", "") }, Modifier.fillMaxWidth(), singleLine = true)
        TextButton(onClick = { save(settings.copy(name = name.trim())) }, enabled = valid) { Text("Kaydet") }
    }
}

@Composable
private fun PairedComputer(computer: Computer, onRemove: () -> Unit) {
    var asking by remember { mutableStateOf(false) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(computer.name, Modifier.weight(1f))
        TextButton(onClick = { asking = true }) { Text("Eşlemeyi kaldır", color = MaterialTheme.colorScheme.error) }
    }
    if (asking) AlertDialog(
        onDismissRequest = { asking = false },
        title = { Text("Eşleme kaldırılsın mı?") },
        text = { Text("${computer.name} bu telefona, bu telefon da ona erişemez. Dosyaların silinmez.") },
        confirmButton = { TextButton(onClick = { asking = false; onRemove() }) { Text("Kaldır") } },
        dismissButton = { TextButton(onClick = { asking = false }) { Text("Vazgeç") } },
    )
}

@Composable
private fun Setting(title: String, note: String? = null, content: @Composable () -> Unit) = Panel {
    Text(title, style = MaterialTheme.typography.titleMedium)
    note?.let { Muted(it) }
    content()
}

@Composable
private fun Muted(text: String) = Text(text, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun <T> Choices(all: List<Pair<T, String>>, chosen: T, onChoose: (T) -> Unit) =
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        all.forEach { (value, title) -> FilterChip(value == chosen, { onChoose(value) }, { Text(title) }) }
    }
