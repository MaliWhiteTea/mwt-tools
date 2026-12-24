package com.maliwhitetea.mwttools

import android.Manifest
import android.annotation.SuppressLint
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.PowerManager
import android.provider.Settings as System
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.core.net.toUri
import androidx.lifecycle.lifecycleScope
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

class MainActivity : ComponentActivity() {
    /** Goes up when the user returns, so that permissions are looked at again. */
    private var visits by mutableIntStateOf(0)
    private var onScreen by mutableStateOf(false)
    private var message by mutableStateOf<String?>(null)
    private var browsing by mutableStateOf<Computer?>(null)
    private var inSettings by mutableStateOf(false)
    private var working by mutableStateOf(false)
    private var sendTo: String? = null
    /** How each computer was reached last. Null: it was not; no entry: not known yet. */
    private val routes = mutableStateMapOf<String, String?>()
    /** The computer that a button was pressed for, until that has worked or failed. */
    private var opening by mutableStateOf<String?>(null)
    private var openingJob: Job? = null

    private val scan = registerForActivityResult(ScanContract()) { it.contents?.let(::pair) }
    private val pick = registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        sendTo?.let { if (uris.isNotEmpty()) Link.send(it, uris) }
    }
    private val askNotifications = registerForActivityResult(ActivityResultContracts.RequestPermission()) { visits++ }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // File names of the computer do not belong in the app switcher.
        if (Build.VERSION.SDK_INT >= 33) setRecentsScreenshotEnabled(false)
        Link.start()
        setContent {
            AppTheme {
                val dark = isDark()
                // The clock and battery stay readable on the chosen colors.
                LaunchedEffect(dark) {
                    val bars = if (dark) SystemBarStyle.dark(Color.TRANSPARENT) else SystemBarStyle.light(Color.TRANSPARENT, Color.TRANSPARENT)
                    enableEdgeToEdge(bars, bars)
                }
                Surface(Modifier.fillMaxSize()) {
                    val computers by Link.computers.collectAsState()
                    LaunchedEffect(computers) { computers?.let { LinkService.update(this@MainActivity, it.isNotEmpty()) } }
                    val computer = browsing
                    if (computer != null && computers?.any { it.id == computer.id } == true) {
                        BackHandler { stopBrowsing() }
                        Browser(computer, ::stopBrowsing)
                    } else if (inSettings) {
                        BackHandler { inSettings = false }
                        SettingsScreen(computers.orEmpty(), { act { Link.unpair(it.id) } }) { inSettings = false }
                    } else {
                        Home(computers)
                    }
                    message?.let { text ->
                        AlertDialog(
                            onDismissRequest = { message = null },
                            confirmButton = { TextButton(onClick = { message = null }) { Text("Tamam") } },
                            text = { Text(text) },
                        )
                    }
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        onScreen = true
        Updates.visible = true
        visits++
    }

    override fun onStop() {
        super.onStop()
        onScreen = false
        Updates.visible = false
        // Old news by the time the user returns.
        routes.clear()
        if (!isChangingConfigurations) stopBrowsing()
    }

    private fun stopBrowsing() {
        if (browsing == null) return
        browsing = null
        Link.browsing = false
        Link.lock()
    }

    /** Runs one action at a time and shows what went wrong. */
    private fun act(work: suspend () -> Unit) {
        if (working) return
        working = true
        lifecycleScope.launch {
            try {
                work()
            } catch (_: FingerCancelled) {
            } catch (e: Exception) {
                message = e.message ?: e.toString()
            } finally {
                working = false
            }
        }
    }

    private fun startScan() = scan.launch(
        ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE).setPrompt("Bilgisayardaki eşleme kodunu okut").setBeepEnabled(false)
            .setOrientationLocked(true)
    )

    private fun pair(text: String) = act {
        val toSign = Link.pairMessage(text)
        val signature = signWithFinger(Keys.fingerSignatureForPairing(), "Bilgisayarla eşle", toSign)
        Link.pair(text, Keys.fingerPublic(), signature)
        if (checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED && Build.VERSION.SDK_INT >= 33) {
            askNotifications.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
    }

    /**
     * Does something with one computer and leaves the others usable: pressing
     * a button of another one replaces it. `reach` asks the computer for
     * something first, so that one that is off is noticed soon.
     */
    private fun <T> withComputer(computer: Computer, reach: suspend () -> T, work: suspend (T) -> Unit) {
        val unreachable = "${computer.name} bilgisayarına şu an ulaşılamıyor. Bilgisayarın açık, MWT Tools'un çalışıyor ve internete ya da aynı ağa bağlı olduğundan emin ol."
        openingJob?.cancel()
        opening = null
        if (computer.id in routes && routes[computer.id] == null) {
            message = unreachable
            return
        }
        opening = computer.id
        openingJob = lifecycleScope.launch {
            val self = coroutineContext[Job]
            try {
                val reached = try {
                    Link.soon(reach)
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    routes[computer.id] = null
                    throw if (e is Unanswered) LinkError(unreachable) else e
                }
                work(reached)
            } catch (e: CancellationException) {
                throw e
            } catch (_: FingerCancelled) {
            } catch (e: Exception) {
                message = e.message ?: e.toString()
            } finally {
                if (openingJob === self) opening = null
            }
        }
    }

    private fun chooseFiles(computer: Computer) = withComputer(computer, { Link.ping(computer.id) }) {
        if (!onScreen) return@withComputer
        sendTo = computer.id
        pick.launch(arrayOf("*/*"))
    }

    private fun browse(computer: Computer) = withComputer(computer, { Link.challenge(computer.id) }) { challenge ->
        val signed = signWithFinger(Keys.fingerSignature(), "${computer.name} dosyalarını aç", challenge)
        try {
            Link.unlock(computer.id, signed)
        } catch (e: CancellationException) {
            // It may have been unlocked although nobody waits for it any more.
            Link.lock()
            throw e
        }
        Link.browsing = true
        browsing = computer
    }

    // --------------------------------------------------------- screens

    @Composable
    private fun Home(computers: List<Computer>?) = Column(
        Modifier.safeDrawingPadding().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        val transfer by Link.transfer.collectAsState()
        val error by Link.error.collectAsState()
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("MWT Tools", Modifier.weight(1f).padding(vertical = 8.dp), style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.Bold)
            TextButton(onClick = { inSettings = true }) { Text("Ayarlar") }
        }
        TransferCard(transfer) { Link.transfer.value = null }
        error?.let { Panel { Text(it, color = MaterialTheme.colorScheme.error) } }
        if (computers == null) return@Column
        if (computers.isEmpty()) {
            Panel {
                Text("Bilgisayarını eşle", style = MaterialTheme.typography.titleLarge)
                Text(
                    "Bilgisayarda MWT Tools'u aç, Cihazlarım › Eşleme kodu göster'e bas. Sonra kodu buradan okut. Bu bir kez yapılır.",
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Button(onClick = ::startScan, Modifier.fillMaxWidth(), enabled = !working) { Text("Bilgisayar eşle") }
            }
        } else {
            computers.forEach { ComputerCard(it) }
            Setup()
            TextButton(onClick = ::startScan, enabled = !working) { Text("Başka bir bilgisayar eşle") }
        }
    }

    @Composable
    private fun ComputerCard(computer: Computer) = Panel {
        val route = routes[computer.id]
        val free = !working && opening != computer.id
        val cableChanges by Link.cableChanges.collectAsState()
        LaunchedEffect(computer.id, visits, cableChanges) {
            while (onScreen) {
                val found = runCatching { Link.ping(computer.id) }.getOrNull()
                // An interrupted look says nothing about the computer.
                ensureActive()
                if (!onScreen) break
                routes[computer.id] = found
                // Look again soon when a button finds out that it is gone.
                if (found != null) withTimeoutOrNull(20_000) { snapshotFlow { routes[computer.id] }.first { it == null } } else delay(5_000)
            }
        }
        Text(computer.name, style = MaterialTheme.typography.titleLarge)
        Text(
            when (route) {
                "cable" -> "Bağlı · Kablo"
                "local" -> "Bağlı · Yerel Ağ"
                "internet" -> "Bağlı · İnternet"
                "relay" -> "Bağlı · Sunucu"
                else -> if (computer.id in routes) "Şu an ulaşılamıyor" else "Aranıyor…"
            },
            color = if (route != null) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Button(onClick = { chooseFiles(computer) }, Modifier.fillMaxWidth(), enabled = free) { Text("Dosya gönder") }
        OutlinedButton(onClick = { browse(computer) }, Modifier.fillMaxWidth(), enabled = free) { Text("Bilgisayarın dosyalarını aç") }
    }

    /** What still keeps the phone from being reachable all the time. */
    @SuppressLint("BatteryLife")
    @Composable
    private fun Setup() {
        val preferences = remember { getSharedPreferences("setup", MODE_PRIVATE) }
        var autostartSeen by remember { mutableStateOf(preferences.getBoolean("autostart", false)) }
        val missing = remember(visits, autostartSeen) {
            buildList {
                if (!getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(packageName)) add(
                    Step("Arka planda çalışma", "Ekran kapalıyken de bağlı kalmak için gerekir.") {
                        open(Intent(System.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, "package:$packageName".toUri()))
                    }
                )
                if (!Environment.isExternalStorageManager()) add(
                    Step("Tüm dosyalara erişim", "Bilgisayarından bu telefondaki dosyalara bakabilmek için gerekir. Dosya göndermek için gerekmez.") {
                        open(Intent(System.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, "package:$packageName".toUri()))
                    }
                )
                if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) add(
                    Step("Bildirimler", "Dosya geldiğinde haber vermek için.") { askNotifications.launch(Manifest.permission.POST_NOTIFICATIONS) }
                )
                // Xiaomi does not tell apps whether this is on.
                if (Build.MANUFACTURER.equals("xiaomi", true) && !autostartSeen) add(
                    Step("Otomatik başlatma", "Telefon yeniden başlayınca da bağlı kalmak için listede MWT Tools'u aç.") {
                        preferences.edit().putBoolean("autostart", true).apply()
                        autostartSeen = true
                        val page = ComponentName("com.miui.securitycenter", "com.miui.permcenter.autostart.AutoStartManagementActivity")
                        open(Intent().setComponent(page))
                    }
                )
            }
        }
        if (missing.isEmpty()) return
        Panel {
            Text("Hep bağlı kalması için", style = MaterialTheme.typography.titleMedium)
            missing.forEach { step ->
                Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
                    Column(Modifier.weight(1f)) {
                        Text(step.title)
                        Text(step.why, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
                    }
                    TextButton(onClick = step.fix) { Text("Aç") }
                }
            }
        }
    }

    private class Step(val title: String, val why: String, val fix: () -> Unit)

    private fun open(intent: Intent) {
        runCatching { startActivity(intent) }.onFailure {
            startActivity(Intent(System.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))
        }
    }
}
