package com.maliwhitetea.mwttools

import android.text.format.DateUtils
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
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import java.text.Collator
import java.util.Locale

private enum class Sort(val title: String) { NAME("Ada göre"), DATE("En yeni önce"), SIZE("En büyük önce"), TYPE("Türe göre") }

private val byName = Collator.getInstance(Locale.forLanguageTag("tr")).let { c -> Comparator<Entry> { a, b -> c.compare(a.name, b.name) } }

private fun Sort.order(): Comparator<Entry> = compareBy<Entry> { !it.isDir }.then(
    when (this) {
        Sort.NAME -> byName
        Sort.DATE -> compareByDescending<Entry> { it.mtime }.then(byName)
        Sort.SIZE -> compareByDescending<Entry> { it.size }.then(byName)
        Sort.TYPE -> compareBy<Entry> { if (it.isDir) "" else it.name.substringAfterLast('.', "").lowercase() }.then(byName)
    }
)

/** Roots ("/" and "C:/") already end with a slash. */
private fun contains(folder: String, path: String) = path == folder || path.startsWith(if (folder.endsWith("/")) folder else "$folder/")

/** "/home/a" → "/home" → "/"; "C:/a" → "C:/" → null */
private fun above(path: String): String? {
    if (path.endsWith("/")) return null
    val cut = path.substringBeforeLast('/')
    return if (cut.contains('/')) cut else "$cut/"
}

/** Files of the computer. Only reachable after a fingerprint. */
@Composable
fun Browser(computer: Computer, onClose: () -> Unit) {
    val context = LocalContext.current
    val preferences = remember { context.getSharedPreferences("browser", android.content.Context.MODE_PRIVATE) }
    var places by remember { mutableStateOf<List<Place>>(emptyList()) }
    var path by remember { mutableStateOf<String?>(null) }
    var entries by remember { mutableStateOf<List<Entry>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var picked by remember { mutableStateOf<Set<String>>(emptySet()) }
    var hidden by remember { mutableStateOf(false) }
    var sort by remember { mutableStateOf(Sort.entries.find { it.name == preferences.getString("sort", null) } ?: Sort.NAME) }
    var sorting by remember { mutableStateOf(false) }
    // null: not searching
    var query by remember { mutableStateOf<String?>(null) }
    var complete by remember { mutableStateOf(true) }
    var attempt by remember { mutableIntStateOf(0) }
    val transfer by Link.transfer.collectAsState()

    fun open(to: String) {
        query = null
        entries = null
        picked = emptySet()
        path = to
    }

    /** Without a fingerprint there is nothing to show. */
    fun failed(e: Throwable) {
        if (e is CancellationException) throw e
        if (e.message == LOCKED) onClose() else error = e.message
    }

    LaunchedEffect(attempt) {
        if (places.isNotEmpty()) return@LaunchedEffect
        error = null
        runCatching { Link.remotePlaces(computer.id) }.fold({ places = it; path = it.firstOrNull()?.path }, ::failed)
    }
    val text = query?.trim().orEmpty()
    LaunchedEffect(path, attempt, text, if (text.isEmpty()) null else hidden) {
        val at = path ?: return@LaunchedEffect
        error = null
        entries = null
        picked = emptySet()
        if (text.isEmpty()) {
            complete = true
            runCatching { Link.list(computer.id, at) }.fold({ entries = it }, ::failed)
        } else {
            // Wait until the typing stops.
            delay(500)
            runCatching { Link.search(computer.id, at, text, hidden) }.fold({ entries = it.first; complete = it.second }, ::failed)
        }
    }

    val at = path
    // The place we are in: the longest one that contains the path.
    val place = places.filter { at != null && contains(it.path, at) }.maxByOrNull { it.path.length }
    // "Up" may leave the place, for example from the home folder to "/home".
    val up = at?.let(::above)?.takeIf { p -> places.any { contains(it.path, p) } }
    val crumbs = buildList {
        if (at == null || place == null) return@buildList
        add(place)
        var walked = place.path.trimEnd('/')
        for (part in at.removePrefix(place.path).split('/').filter { it.isNotEmpty() }) {
            walked += "/$part"
            add(Place(part, walked))
        }
    }
    BackHandler(enabled = query != null || crumbs.size > 1) {
        if (query != null) query = null else open(crumbs[crumbs.size - 2].path)
    }

    val shown = remember(entries, hidden, sort) { entries?.filter { hidden || !it.hidden }?.sortedWith(sort.order()) }
    val selection = shown?.filter { it.path in picked }.orEmpty()
    val muted = MaterialTheme.colorScheme.onSurfaceVariant

    Column(Modifier.fillMaxSize().safeDrawingPadding()) {
        Row(Modifier.padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = onClose) { Text("Kapat") }
            Text(computer.name, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMedium)
            TextButton(onClick = { query = if (query == null) "" else null }, enabled = at != null) { Text(if (query == null) "Ara" else "Aramayı kapat") }
        }
        query?.let { q ->
            OutlinedTextField(
                q, { query = it.take(100) }, Modifier.fillMaxWidth().padding(horizontal = 16.dp), singleLine = true,
                placeholder = { Text("${crumbs.lastOrNull()?.name ?: ""} ve alt klasörlerinde ara") },
            )
        }
        Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp), Arrangement.spacedBy(8.dp)) {
            places.forEach { p -> FilterChip(p == place, { open(p.path) }, { Text(p.name) }) }
        }
        Row(Modifier.padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = { up?.let(::open) }, enabled = up != null) { Text("↑ Üst") }
            // Starts at the end, where the open folder is.
            val scroll = rememberScrollState()
            LaunchedEffect(crumbs.size, scroll.maxValue) { scroll.scrollTo(scroll.maxValue) }
            Row(Modifier.weight(1f).horizontalScroll(scroll), verticalAlignment = Alignment.CenterVertically) {
                crumbs.forEachIndexed { i, c ->
                    if (i > 0) Text("›", color = muted)
                    val last = i == crumbs.lastIndex
                    Text(
                        c.name, Modifier.clickable(enabled = !last) { open(c.path) }.padding(horizontal = 6.dp, vertical = 12.dp),
                        color = if (last) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.primary,
                        fontWeight = if (last) FontWeight.SemiBold else null, maxLines = 1,
                    )
                }
            }
        }
        Row(Modifier.padding(horizontal = 16.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
            Box {
                FilterChip(false, { sorting = true }, { Text("${sort.title} ▾") })
                DropdownMenu(sorting, { sorting = false }) {
                    Sort.entries.forEach {
                        DropdownMenuItem({ Text(it.title, fontWeight = if (it == sort) FontWeight.Bold else null) }, {
                            sort = it
                            sorting = false
                            preferences.edit().putString("sort", it.name).apply()
                        })
                    }
                }
            }
            FilterChip(hidden, { hidden = !hidden }, { Text("Gizliler") })
            shown?.let { Text("${it.size} öğe", color = muted, style = MaterialTheme.typography.bodySmall) }
        }
        HorizontalDivider(Modifier.padding(top = 4.dp))
        Box(Modifier.weight(1f).fillMaxWidth(), Alignment.Center) {
            when {
                error != null -> Column(Modifier.padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(error!!, color = MaterialTheme.colorScheme.error)
                    TextButton(onClick = { attempt++ }) { Text("Yeniden dene") }
                }
                shown == null -> CircularProgressIndicator()
                shown.isEmpty() -> Text(if (text.isEmpty()) "Bu klasör boş." else "Bulunamadı.", color = muted)
                else -> LazyColumn(Modifier.fillMaxSize()) {
                    if (!complete) item {
                        Text("Çok fazla sonuç var, hepsi gösterilmiyor. Daha uzun bir ad yaz ya da bir alt klasörde ara.", Modifier.padding(16.dp), color = muted)
                    }
                    items(shown, key = { it.path }) { e ->
                        // Results come from many folders, so say which one.
                        val folder = if (text.isEmpty()) null else e.path.removePrefix(at.orEmpty()).trim('/').substringBeforeLast('/', "")
                        EntryRow(e, folder, e.path in picked, { picked = if (e.path in picked) picked - e.path else picked + e.path }) { open(e.path) }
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

@Composable
private fun EntryRow(e: Entry, folder: String?, picked: Boolean, onPick: () -> Unit, onOpen: () -> Unit) = Row(
    Modifier.fillMaxWidth().clickable { if (e.isDir) onOpen() else onPick() }.heightIn(min = 56.dp).padding(horizontal = 8.dp),
    verticalAlignment = Alignment.CenterVertically,
) {
    val context = LocalContext.current
    Checkbox(picked, { onPick() })
    Text(if (e.isDir) "📁" else "📄", Modifier.padding(end = 10.dp))
    Column(Modifier.weight(1f)) {
        Text(e.name, maxLines = 2, overflow = TextOverflow.Ellipsis)
        val date = remember(e.mtime) {
            DateUtils.formatDateTime(context, e.mtime * 1000, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME or DateUtils.FORMAT_SHOW_YEAR or DateUtils.FORMAT_NUMERIC_DATE)
        }
        Text(
            listOfNotNull(folder?.ifEmpty { null }, if (e.isDir) null else formatSize(e.size), date).joinToString(" · "),
            color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.StartEllipsis,
        )
    }
    if (e.isDir) Text("›", Modifier.padding(horizontal = 8.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
}
