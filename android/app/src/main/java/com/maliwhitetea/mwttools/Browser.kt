package com.maliwhitetea.mwttools

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.Collator
import java.util.Locale

/** Files of the computer. Only reachable after a fingerprint. */
@Composable
fun Browser(computer: Computer, onClose: () -> Unit) {
    var places by remember { mutableStateOf<List<Place>>(emptyList()) }
    var place by remember { mutableStateOf<Place?>(null) }
    var path by remember { mutableStateOf<String?>(null) }
    var entries by remember { mutableStateOf<List<Entry>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var picked by remember { mutableStateOf<Set<String>>(emptySet()) }
    var hidden by remember { mutableStateOf(false) }
    var attempt by remember { mutableIntStateOf(0) }
    val transfer by Link.transfer.collectAsState()

    fun open(to: String) {
        entries = null
        picked = emptySet()
        path = to
    }

    /** What to do about an error; without a fingerprint there is nothing to show. */
    fun failed(e: Throwable) {
        if (e.message == LOCKED) onClose() else error = e.message
    }

    LaunchedEffect(attempt) {
        if (places.isNotEmpty()) return@LaunchedEffect
        error = null
        runCatching { Link.remotePlaces(computer.id) }.fold({
            places = it
            place = it.firstOrNull()
            path = it.firstOrNull()?.path
        }, ::failed)
    }
    LaunchedEffect(path, attempt) {
        val at = path ?: return@LaunchedEffect
        error = null
        runCatching { Link.list(computer.id, at) }.fold({ found ->
            val collator = Collator.getInstance(Locale.forLanguageTag("tr"))
            entries = found.sortedWith(compareBy<Entry> { !it.isDir }.thenComparing({ it.name }, collator))
        }, { if (it is kotlinx.coroutines.CancellationException) throw it else failed(it) })
    }

    // "C:/Users" → "C:/", "/home" → "/", never above the chosen place.
    val at = path
    val root = place?.path
    val parent = if (at == null || root == null || at == root) null else {
        val cut = at.substringBeforeLast('/')
        if (cut.length < root.length) root else cut
    }
    BackHandler(enabled = parent != null) { parent?.let(::open) }

    val shown = entries?.filter { hidden || !it.hidden }
    val selection = shown?.filter { it.path in picked }.orEmpty()

    Column(Modifier.fillMaxSize().safeDrawingPadding()) {
        Row(Modifier.padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = { parent?.let(::open) ?: onClose() }) { Text(if (parent != null) "‹ Geri" else "‹ Kapat") }
            Text(
                at?.trimEnd('/')?.substringAfterLast('/')?.takeIf { parent != null } ?: computer.name,
                Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMedium,
            )
            FilterChip(hidden, { hidden = !hidden }, { Text("Gizliler") }, Modifier.padding(end = 8.dp))
        }
        Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp), Arrangement.spacedBy(8.dp)) {
            places.forEach { p -> FilterChip(p == place, { place = p; open(p.path) }, { Text(p.name) }) }
        }
        HorizontalDivider()
        Box(Modifier.weight(1f).fillMaxWidth(), Alignment.Center) {
            when {
                error != null -> Column(Modifier.padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(error!!, color = MaterialTheme.colorScheme.error)
                    TextButton(onClick = { attempt++ }) { Text("Yeniden dene") }
                }
                shown == null -> CircularProgressIndicator()
                shown.isEmpty() -> Text("Bu klasör boş.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                else -> LazyColumn(Modifier.fillMaxSize()) {
                    items(shown, key = { it.path }) { e ->
                        val toggle = { picked = if (e.path in picked) picked - e.path else picked + e.path }
                        Row(
                            Modifier.fillMaxWidth().clickable { if (e.isDir) open(e.path) else toggle() }
                                .heightIn(min = 52.dp).padding(horizontal = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Checkbox(e.path in picked, { toggle() })
                            Text(if (e.isDir) "📁" else "📄", Modifier.padding(end = 10.dp))
                            Text(e.name, Modifier.weight(1f), maxLines = 2, overflow = TextOverflow.Ellipsis)
                            Text(
                                if (e.isDir) "›" else formatSize(e.size),
                                Modifier.padding(horizontal = 8.dp), color = MaterialTheme.colorScheme.onSurfaceVariant,
                                style = MaterialTheme.typography.bodySmall,
                            )
                        }
                    }
                }
            }
        }
        Column(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), Arrangement.spacedBy(8.dp)) {
            TransferCard(transfer) { Link.transfer.value = null }
            if (selection.isNotEmpty() && transfer !is Transfer.Running) {
                Button(onClick = { Link.fetch(computer.id, selection); picked = emptySet() }, Modifier.fillMaxWidth()) {
                    Text("${selection.size} öğeyi telefona indir")
                }
            }
        }
    }
}
