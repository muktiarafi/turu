package com.muktiarafi.turu

import android.content.ClipData
import android.content.ClipboardManager
import android.util.Log
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import com.muktiarafi.turu.models.Api
import com.muktiarafi.turu.models.ArmyClientAct
import com.muktiarafi.turu.models.ArmyGearView
import com.muktiarafi.turu.models.ClientLog
import kotlinx.coroutines.delay
import kotlinx.serialization.DeserializationStrategy
import kotlinx.serialization.json.Json

/**
 * Army Control's client pages (`turu_frontend::models::army_client`): a row's gear and logs, asked
 * by its key each time (a page that a slot restart left asks the next slot). One per process.
 */
class ArmyClientPanel {
    var error by mutableStateOf<String?>(null)
        private set

    private var users = 0
    private var client: ModelClient? = null
    private var following: ShellTab? = null

    fun open() { users++ }

    fun close() {
        users = maxOf(0, users - 1)
        if (users == 0) follow(null)
    }

    fun follow(tab: ShellTab?) {
        if (tab?.id == following?.id && tab?.api == following?.api && client != null) return
        if (tab?.id != following?.id) error = null
        following = tab
        client?.stop()
        client = null
        val api = tab?.api ?: return
        val token = tab.token ?: return
        // Only its actions are used: no view to read.
        client = ModelClient(api, token, models = emptyList(), logs = emptyList(), onView = { _, _ -> }, onLog = { _, _, _ -> })
    }

    val ready get() = client != null

    /** An action for a row. */
    fun act(action: ArmyClientAct) {
        val client = client ?: run { error = "This tab is restarting. Try again in a moment."; return }
        client.act(Api.armyClient, action) { error = it }
    }

    /** A quiet read for a row (an error only shows when it fails): `answer` gets it as `reply`. */
    fun <R> read(action: ArmyClientAct, reply: DeserializationStrategy<R>, answer: (R) -> Unit) {
        val client = client ?: return
        client.act(Api.armyClient, action, reply, answer) { e -> if (e != null) error = e }
    }
}

@Composable
private fun FollowClient(state: ShellState, panel: ArmyClientPanel) {
    DisposableEffect(Unit) {
        panel.open()
        onDispose { panel.close() }
    }
    LaunchedEffect(state.tabs.active?.id, state.tabs.active?.api) { panel.follow(state.tabs.active) }
}

/**
 * Army Control > a row's ⋮ > Gear (docs/ARMY_EQUIPMENT_PROPOSAL.md): the account, online or not,
 * its bank's age and Refresh, then each slot with what's worn and what it could wear instead
 * (inventory first, then bank) with Equip. A running script is stopped first only when asked.
 */
@Composable
fun ArmyGearPage(state: ShellState, panel: ArmyClientPanel, key: String, label: String) {
    FollowClient(state, panel)
    var view by remember { mutableStateOf<ArmyGearView?>(null) }
    var stop by remember { mutableStateOf(false) }
    val picked = remember { mutableStateMapOf<String, Long>() }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    // The gear file is read again each second while on screen, as the egui window does.
    LaunchedEffect(key, state.tabs.active?.api, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                if (panel.ready) {
                    panel.read(ArmyClientAct.gear(key), ArmyGearView.serializer()) { view = it }
                }
                delay(1000)
            }
        }
    }
    Column(Modifier.fillMaxSize()) {
        PageBar("Gear: $label", onBack = { state.back() })
        val v = view ?: run {
            Text(panel.error ?: "Loading gear…", color = if (panel.error != null) Turu.Danger else Turu.Muted, modifier = Modifier.padding(20.dp))
            return@Column
        }
        val busy = v.busy.isNotEmpty()
        val canEquip = v.online && !busy && (v.script.isEmpty() || stop)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
            Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp, top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(8.dp).clip(CircleShape).background(if (v.online) Turu.Success else Turu.Muted))
                Spacer(Modifier.width(8.dp))
                Column(Modifier.weight(1f)) {
                    Text(if (v.online) "Online" else "Offline", style = MaterialTheme.typography.bodyMedium)
                    Text(v.bank, style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
                }
                TextButton(onClick = { panel.act(ArmyClientAct.refresh(key)) }, enabled = v.online && !busy, modifier = Modifier.heightIn(min = 48.dp)) { Text("Refresh") }
            }
            if (v.script.isNotEmpty()) {
                Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text("Stop the script first")
                        Text("${v.script} is running. Changing gear requires stopping it first, and it won't restart automatically.", style = MaterialTheme.typography.bodySmall, color = Turu.Warning)
                    }
                    Switch(checked = stop, onCheckedChange = { stop = it })
                }
            }
            HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f), modifier = Modifier.padding(vertical = 4.dp))
            if (!v.known) {
                Text("No gear data yet. Log in on this account first to load its gear.", style = MaterialTheme.typography.bodySmall, color = Turu.Muted, modifier = Modifier.padding(16.dp))
            }
            v.slots.forEach { slot ->
                val worn = slot.choices.firstOrNull { it.worn }
                val choice = picked[slot.slot]?.let { id -> slot.choices.firstOrNull { it.id == id } }
                Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Picker(
                            label = slot.slot,
                            value = (choice ?: worn)?.id?.toString().orEmpty(),
                            options = slot.choices.map { it.id.toString() to it.label },
                            loading = false,
                            empty = "No items for this slot",
                            none = slot.worn,
                        ) { id ->
                            val item = id.toLong()
                            if (item == worn?.id) picked.remove(slot.slot) else picked[slot.slot] = item
                        }
                    }
                    Spacer(Modifier.width(8.dp))
                    FilledTonalButton(
                        onClick = {
                            val c = choice ?: return@FilledTonalButton
                            picked.remove(slot.slot)
                            panel.act(ArmyClientAct.equip(key, c.id, c.label.substringBefore(" ("), stop))
                        },
                        enabled = canEquip && choice != null && choice.id != worn?.id,
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Equip") }
                }
            }
            Spacer(Modifier.size(8.dp))
        }
        val line = panel.error ?: if (busy) "${v.busy}…" else v.last.ifEmpty { null }
        if (line != null) {
            HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f))
            Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                if (busy) {
                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = Turu.Accent)
                    Spacer(Modifier.width(10.dp))
                }
                Text(
                    line,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (panel.error != null || (!busy && !v.lastOk)) Turu.Danger else Turu.Muted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/** Most lines a log keeps on the page. */
private const val LOG_LINES = 2000

/**
 * Army Control > a row's ⋮ > Logs: the client's script or debug log, read every two seconds from
 * where it left off, kept at the newest line; selectable. ⋮: Copy. The full window saves to a file.
 */
@Composable
fun ArmyLogsPage(state: ShellState, panel: ArmyClientPanel, key: String, label: String, fullWindow: () -> Unit) {
    FollowClient(state, panel)
    var kind by remember { mutableStateOf("script") }
    val lines = remember(kind) { mutableStateListOf<String>() }
    var dropped by remember(kind) { mutableStateOf(0L) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(key, kind, state.tabs.active?.api, lifecycle) {
        var next = 0uL
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                if (panel.ready) {
                    panel.read(ArmyClientAct.logs(key, kind, next), ClientLog.serializer()) { got ->
                        lines.addAll(got.lines)
                        val over = lines.size - LOG_LINES
                        if (over > 0) {
                            lines.removeRange(0, over)
                            dropped += over
                        }
                        next = got.next
                    }
                }
                delay(2000)
            }
        }
    }
    val context = LocalContext.current
    Column(Modifier.fillMaxSize()) {
        PageBar("Logs: $label", onBack = { state.back() }) {
            FullWindowMenu("Open Army Control to save logs to a file", fullWindow) { close ->
                DropdownMenuItem(
                    text = { Text("Copy") },
                    enabled = lines.isNotEmpty(),
                    onClick = {
                        close()
                        context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Logs", lines.joinToString("\n")))
                    },
                )
                HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f))
            }
        }
        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            for ((name, title) in listOf("script" to "Script", "debug" to "Debug")) {
                FilterChip(
                    selected = kind == name,
                    onClick = { kind = name },
                    label = { Text(title) },
                    colors = FilterChipDefaults.filterChipColors(selectedContainerColor = Turu.AccentTint, selectedLabelColor = Turu.Text, labelColor = Turu.Muted),
                )
            }
            Text("${lines.size} lines", style = MaterialTheme.typography.bodySmall, color = Turu.Muted, modifier = Modifier.weight(1f))
        }
        panel.error?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = Turu.Danger, modifier = Modifier.padding(horizontal = 16.dp)) }
        val list = rememberLazyListState()
        LaunchedEffect(dropped + lines.size) { if (lines.isNotEmpty()) list.scrollToItem(lines.size - 1) }
        Column(
            Modifier
                .weight(1f)
                .fillMaxWidth()
                .padding(start = 12.dp, end = 12.dp, top = 4.dp, bottom = 8.dp)
                .clip(MaterialTheme.shapes.medium)
                .background(Turu.Inset)
                .border(1.dp, Turu.Edge, MaterialTheme.shapes.medium),
        ) {
            if (lines.isEmpty()) {
                Text("Nothing logged yet", style = MaterialTheme.typography.bodySmall, color = Turu.Muted, modifier = Modifier.padding(12.dp))
                return@Column
            }
            SelectionContainer {
                LazyColumn(Modifier.fillMaxSize().horizontalScroll(rememberScrollState()), state = list) {
                    itemsIndexed(lines, key = { i, _ -> dropped + i }) { _, line ->
                        Text(line, style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, softWrap = false, modifier = Modifier.padding(horizontal = 10.dp, vertical = 1.dp))
                    }
                }
            }
        }
    }
}
