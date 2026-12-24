package com.muktiarafi.turu

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.os.Build
import android.util.Log
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import androidx.core.net.toUri
import com.muktiarafi.turu.models.Api
import com.muktiarafi.turu.models.CoolingNoticeView
import com.muktiarafi.turu.models.PromptAnswer
import com.muktiarafi.turu.models.PromptView
import com.muktiarafi.turu.models.PromptsAct
import com.muktiarafi.turu.models.PromptsView
import com.muktiarafi.turu.models.RailAct
import com.muktiarafi.turu.shared.CrashReports
import kotlinx.serialization.json.Json

/**
 * What the tab on screen asks of the user (`turu_frontend::models::prompts`): a script's message
 * box, Butler's notice, the crash notice, the Tab Limit, a graphics tip; one at a time. Followed
 * whenever a tab shows, the panel open or not; while it's read, the slot's egui leaves them to it.
 */
class PromptsPanel {
    var prompt by mutableStateOf<PromptView?>(null)
        private set

    /** The prompt answered and not yet gone from the view: not shown again meanwhile. */
    private var answered: String? = null

    private var client: ModelClient? = null
    private var following: ShellTab? = null
    private val json = Json { ignoreUnknownKeys = true }

    fun follow(tab: ShellTab?) {
        if (tab?.id == following?.id && tab?.api == following?.api && client != null) return
        following = tab
        client?.stop()
        client = null
        prompt = null
        val api = tab?.api ?: return
        val token = tab.token ?: return
        client = ModelClient(
            api, token, models = listOf(Api.prompts), logs = emptyList(),
            onView = { _, text ->
                runCatching { json.decodeFromString<PromptsView>(text) }
                    .onSuccess { v ->
                        if (v.prompt?.id != answered) answered = null
                        prompt = v.prompt?.takeIf { it.id != answered }
                    }
                    .onFailure { Log.e(ModelClient.TAG, "/models/prompts doesn't decode: $it") }
            },
            onLog = { _, _, _ -> },
        ).also { it.start() }
    }

    /**
     * Answers the prompt with its button `button` (-1: closed without one). `window` gets an egui
     * window to open, `open` a native screen ("app_options"), `report` a crash report to show (its
     * name: the crash notice's Show report).
     */
    fun answer(p: PromptView, button: Int, window: (String) -> Unit, open: (String) -> Unit, report: (String) -> Unit) {
        answered = p.id
        prompt = null
        val answer = PromptsAct.answer(p.id, button.takeIf { it >= 0 }?.toUInt())
        client?.act(Api.prompts, answer, PromptAnswer.serializer(), { reply ->
            reply.window.takeIf { it.isNotEmpty() }?.let(window)
            if (reply.report.isNotEmpty()) report(reply.report) else reply.open.takeIf { it.isNotEmpty() }?.let(open)
        }) { e -> if (e != null) Log.w(ModelClient.TAG, "prompt answer: $e") }
    }
}

/** Opens `url` in the system's browser (or what handles it), quietly when nothing does. */
fun openLink(context: Context, url: String) {
    try {
        context.startActivity(Intent(Intent.ACTION_VIEW, url.toUri()))
    } catch (e: ActivityNotFoundException) {
        Log.w(ModelClient.TAG, "Nothing opens $url: $e")
    }
}

/**
 * The prompt as a Material dialog: its title, text (a script's or a report's scrolls when long),
 * a smaller note, a link if it has one, and its buttons left to right with the last as the main
 * one. A script's box isn't closed by a tap beside it (its answer would be "closed"); Back still
 * closes it.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PromptsHost(
    state: ShellState,
    panel: PromptsPanel,
    models: TabModels,
    window: (String) -> Unit,
    open: (String) -> Unit,
    report: (String) -> Unit,
) {
    DisposableEffect(Unit) { onDispose { panel.follow(null) } }
    LaunchedEffect(state.tabs.active?.id, state.tabs.active?.api) { panel.follow(state.tabs.active) }
    var dismissedFreeze by remember { mutableStateOf<Pair<Int, Long>?>(null) }
    val p = panel.prompt
    // The tab's own prompts first (a script may be waiting on one), then the cooling and freeze notices.
    if (p == null) {
        state.coolingNotice?.let {
            CoolingNotice(state, it, open)
            return
        }
        val tabId = state.tabs.active?.id ?: 0
        models.rail?.backgroundFreezeSecs?.toLong()?.let { secs ->
            val key = tabId to secs
            if (dismissedFreeze != key) {
                FreezeNotice(
                    secs = secs,
                    onDismiss = {
                        dismissedFreeze = key
                        models.act(Api.rail, RailAct.dismiss_freeze)
                    },
                )
            }
        }
        return
    }
    val script = p.id.startsWith("box:")
    // Raise Tab Limit opens Application Options at the setting.
    val opens = { screen: String ->
        if (p.id == "tab-limit" && screen == "app_options") state.optionsFind = "Tab Limit"
        open(screen)
    }
    val answer = { button: Int -> panel.answer(p, button, window, opens, report) }
    val context = LocalContext.current
    AlertDialog(
        onDismissRequest = { answer(-1) },
        properties = DialogProperties(dismissOnClickOutside = !script),
        title = { Text(p.title) },
        text = {
            Column(Modifier.heightIn(max = 320.dp).verticalScroll(rememberScrollState())) {
                Text(p.text, style = MaterialTheme.typography.bodyMedium, color = Turu.Text)
                if (p.note.isNotEmpty()) {
                    Text(p.note, style = MaterialTheme.typography.bodySmall, color = Turu.Muted, modifier = Modifier.padding(top = 12.dp))
                }
                // "Privacy policy": opens it and leaves the prompt waiting.
                if (p.link.isNotEmpty()) {
                    TextButton(
                        onClick = { openLink(context, p.linkUrl) },
                        contentPadding = PaddingValues(horizontal = 0.dp),
                        modifier = Modifier.padding(top = 4.dp).heightIn(min = 48.dp),
                    ) { Text(p.link, color = Turu.Accent) }
                }
            }
        },
        confirmButton = {
            // The last button is the main one; the others sit before it and wrap when long.
            FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp, androidx.compose.ui.Alignment.End)) {
                p.buttons.forEachIndexed { i, label ->
                    val main = i == p.buttons.lastIndex
                    TextButton(onClick = { answer(i) }, modifier = Modifier.heightIn(min = 48.dp)) {
                        Text(label, color = if (main) Turu.Accent else Turu.Text, fontWeight = if (main) FontWeight.SemiBold else null)
                    }
                }
            }
        },
        containerColor = Turu.Card,
        titleContentColor = Turu.Text,
    )
}

/**
 * The cooling notice (docs/THERMAL_PROPOSAL.md, M2), drawn as the engine's dialogs are: OK, or
 * Options, which opens Application Options at the switch that turns it off.
 */
@Composable
private fun CoolingNotice(state: ShellState, notice: CoolingNoticeView, open: (String) -> Unit) {
    AlertDialog(
        onDismissRequest = { state.coolingNotice = null },
        title = { Text(notice.title) },
        text = { Text(notice.text, style = MaterialTheme.typography.bodyMedium, color = Turu.Text) },
        dismissButton = {
            TextButton(
                onClick = {
                    state.coolingNotice = null
                    state.optionsFind = notice.option
                    open("app_options")
                },
                modifier = Modifier.heightIn(min = 48.dp),
            ) { Text("Options", color = Turu.Text) }
        },
        confirmButton = {
            TextButton(onClick = { state.coolingNotice = null }, modifier = Modifier.heightIn(min = 48.dp)) {
                Text("OK", color = Turu.Accent, fontWeight = FontWeight.SemiBold)
            }
        },
        containerColor = Turu.Card,
        titleContentColor = Turu.Text,
    )
}

/** Extra background-restriction steps for OEMs that freeze apps even when battery optimisation is off. */
internal fun freezeOemNote(
    manufacturer: String? = Build.MANUFACTURER,
    brand: String? = Build.BRAND,
): String? = when {
    CrashReports.transsion(manufacturer, brand) ->
        "On Infinix, TECNO and itel phones, also open Phone Master (or Settings > Battery / Power Marathon) " +
            "to allow Auto-start and background running for Turu, and lock Turu in recent apps."
    CrashReports.colorOs(manufacturer, brand) ->
        "On OPPO, realme and OnePlus phones, also open Settings > Battery > App battery management > Turu " +
            "to allow background activity and auto launch, and lock Turu in recent apps."
    else -> null
}

/**
 * Shown when Android/OEM battery restrictions froze an active slot process in the background
 * (`slots.rs` / `models::rail::note_background_freeze`): lets the user jump straight to Battery
 * settings to set Turu to Unrestricted.
 */
@Composable
private fun FreezeNotice(secs: Long, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val oemNote = remember { freezeOemNote() }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Turu was paused in the background") },
        text = {
            Column(Modifier.heightIn(max = 320.dp).verticalScroll(rememberScrollState())) {
                Text(
                    "Android paused this tab for ${Diagnostics.formatFreezeDuration(secs)} while it was active. " +
                        "Set Turu's battery usage to Unrestricted (and allow background activity) to prevent disconnects.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = Turu.Text,
                )
                if (oemNote != null) {
                    Text(
                        oemNote,
                        style = MaterialTheme.typography.bodySmall,
                        color = Turu.Muted,
                        modifier = Modifier.padding(top = 12.dp),
                    )
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, modifier = Modifier.heightIn(min = 48.dp)) {
                Text("Dismiss", color = Turu.Text)
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    onDismiss()
                    Diagnostics.openBatterySettings(context)
                },
                modifier = Modifier.heightIn(min = 48.dp),
            ) {
                Text("Battery settings", color = Turu.Accent, fontWeight = FontWeight.SemiBold)
            }
        },
        containerColor = Turu.Card,
        titleContentColor = Turu.Text,
    )
}
