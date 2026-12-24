package com.muktiarafi.turu

import android.os.SystemClock
import android.util.Log
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowDropDown
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.muktiarafi.turu.models.Api
import com.muktiarafi.turu.models.CockpitBackend
import com.muktiarafi.turu.models.CockpitChatLine
import com.muktiarafi.turu.models.CockpitChatReq
import com.muktiarafi.turu.models.CockpitEquipReq
import com.muktiarafi.turu.models.CockpitJoinReq
import com.muktiarafi.turu.models.CockpitJumpReq
import com.muktiarafi.turu.models.CockpitLayout
import com.muktiarafi.turu.models.CockpitLoadout
import com.muktiarafi.turu.models.CockpitMonster
import com.muktiarafi.turu.models.CockpitOption
import com.muktiarafi.turu.models.CockpitOptionReq
import com.muktiarafi.turu.models.CockpitOutcome
import com.muktiarafi.turu.models.CockpitOutcomeArea
import com.muktiarafi.turu.models.CockpitPane
import com.muktiarafi.turu.models.CockpitPaneReq
import com.muktiarafi.turu.models.CockpitQuest
import com.muktiarafi.turu.models.CockpitQuestCompleteReq
import com.muktiarafi.turu.models.CockpitSkill
import com.muktiarafi.turu.models.CockpitStage
import com.muktiarafi.turu.models.CockpitTone
import com.muktiarafi.turu.models.CockpitVitals
import com.muktiarafi.turu.models.HeadlessCockpitAct
import com.muktiarafi.turu.models.HeadlessCockpitView
import com.muktiarafi.turu.models.SlotMode
import kotlinx.coroutines.delay
import kotlinx.serialization.json.Json
import java.util.Locale

/** Guard against accidental double-taps immediately confirming an inline destructive prompt. */
private const val CONFIRM_GUARD_MS = 350L

/** Client-side transport error auto-clear duration (matches the server outcome TTL). */
private const val CLIENT_ERROR_TTL_MS = 6_000L

/** The 5 segments shown on Android's landscape cockpit (`ConnectedChoice`). */
internal val ANDROID_COCKPIT_PANES = listOf(
    CockpitPane.OVERVIEW,
    CockpitPane.COMBAT,
    CockpitPane.LOG,
    CockpitPane.CHAT,
    CockpitPane.VAULT,
)

/**
 * Live Headless Cockpit model client (`turu_frontend::models::headless_cockpit`,
 * `docs/HEADLESS_COCKPIT_PROPOSAL.md`, M2): connects only while a headless tab is actively shown
 * on screen and reports the selected pane (`CockpitLayout.NARROW`) so lazy Tier-2 pollers run only
 * for the open pane.
 */
class HeadlessCockpitPanel {
    var view by mutableStateOf<HeadlessCockpitView?>(null)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var activePane by mutableStateOf(CockpitPane.OVERVIEW)
        private set

    private val paneByTab = mutableMapOf<Int, CockpitPane>()
    private var client: ModelClient? = null
    private var following: ShellTab? = null
    private val json = Json { ignoreUnknownKeys = true }

    /** Follows `tab` while it is the visible headless tab, or disconnects when `tab` is null. */
    fun follow(tab: ShellTab?) {
        if (tab?.id == following?.id &&
            tab?.api == following?.api &&
            tab?.token == following?.token &&
            (tab == null || client != null)
        ) {
            return
        }
        val previous = client
        val prevTab = following
        following = tab
        client = null
        view = null
        error = null
        if (previous != null) {
            // Tell the slot the cockpit is no longer visible when leaving headless mode or closing,
            // avoiding any race if the exact same slot is being re-attached immediately.
            val sameSlot = tab != null && prevTab != null && tab.id == prevTab.id && tab.api == prevTab.api
            if (!sameSlot && ModelClient.isShown()) {
                previous.act(Api.headlessCockpit, HeadlessCockpitAct.set_visible(false))
            }
            previous.stop()
        }
        if (tab == null) {
            activePane = CockpitPane.OVERVIEW
            return
        }
        val restored = paneByTab[tab.id] ?: CockpitPane.OVERVIEW
        activePane = restored
        val api = tab.api ?: return
        val token = tab.token ?: return
        client = ModelClient(
            api = api,
            token = token,
            models = listOf(Api.headlessCockpit),
            logs = emptyList(),
            onView = { _, text ->
                runCatching { json.decodeFromString<HeadlessCockpitView>(text) }
                    .onSuccess { view = it }
                    .onFailure { Log.e(ModelClient.TAG, "/models/headless-cockpit doesn't decode: $it") }
            },
            onLog = { _, _, _ -> },
            onResume = { syncActivePane() },
        ).also { created ->
            created.start()
            // Avoid sending HTTP actions while the activity is off-screen; `onResume` syncs on return.
            if (ModelClient.isShown()) {
                created.act(Api.headlessCockpit, HeadlessCockpitAct.set_visible(true))
                created.act(
                    Api.headlessCockpit,
                    HeadlessCockpitAct.set_pane(CockpitPaneReq(restored, CockpitLayout.NARROW)),
                )
            }
        }
    }

    /** Drops remembered panes for closed tabs so reused slot IDs start cleanly on Overview. */
    fun retainTabs(openTabIds: Set<Int>) {
        paneByTab.keys.retainAll(openTabIds)
    }

    /** Switches the active cockpit segment immediately and informs the slot's lazy Tier-2 poller. */
    fun selectPane(pane: CockpitPane) {
        val normalized = normalizeAndroidPane(pane)
        activePane = normalized
        error = null
        following?.id?.let { paneByTab[it] = normalized }
        client?.act(
            Api.headlessCockpit,
            HeadlessCockpitAct.set_pane(CockpitPaneReq(normalized, CockpitLayout.NARROW)),
        )
    }

    private fun syncActivePane() {
        val pane = activePane
        client?.act(Api.headlessCockpit, HeadlessCockpitAct.set_visible(true))
        client?.act(
            Api.headlessCockpit,
            HeadlessCockpitAct.set_pane(CockpitPaneReq(pane, CockpitLayout.NARROW)),
        )
    }

    /** Sends a typed cockpit action (`POST /models/headless-cockpit/do`). */
    fun act(action: HeadlessCockpitAct, onSuccess: () -> Unit = {}) {
        val current = client ?: run {
            error = "This tab is still starting up"
            return
        }
        error = null
        current.act(Api.headlessCockpit, action) { failed ->
            error = failed
            if (failed == null) onSuccess()
        }
    }

    fun clearError() {
        error = null
    }

    fun stop() {
        follow(null)
    }
}

/** Pending inline confirmation (never a blocking system dialog). */
private sealed interface CockpitConfirm {
    val askedAtMs: Long

    data class StopScript(override val askedAtMs: Long) : CockpitConfirm
    data class LogOut(override val askedAtMs: Long) : CockpitConfirm
    data class PublicRoomsOff(override val askedAtMs: Long) : CockpitConfirm
    data class EquipLoadout(val id: String, val name: String, override val askedAtMs: Long) : CockpitConfirm
}

internal fun normalizeAndroidPane(pane: CockpitPane): CockpitPane = when (pane) {
    CockpitPane.OPTIONS -> CockpitPane.VAULT
    else -> pane
}

/**
 * Filters a client-side HTTP/transport error so it never duplicates the model's scrubbed
 * [CockpitOutcome] or leaks unmasked text while Streamer Mode is active.
 */
internal fun visibleClientError(
    clientError: String?,
    outcome: CockpitOutcome?,
    streamer: Boolean,
): String? {
    val err = clientError?.trim()?.takeIf { it.isNotEmpty() } ?: return null
    if (outcome != null && err == outcome.text.trim()) return null
    if (streamer) {
        if (outcome != null) return null
        return when (err) {
            "This tab is still starting up",
            "The tab didn't respond",
            -> err
            else -> "Action failed"
        }
    }
    return err
}

internal fun shouldCollapseHeaderForIme(
    imeVisible: Boolean,
    pane: CockpitPane,
    mapFieldFocused: Boolean,
): Boolean = imeVisible && (pane == CockpitPane.CHAT || (pane == CockpitPane.OVERVIEW && mapFieldFocused))

internal fun sanitizeChannelForSend(channel: String): String =
    if (channel == "zone") "" else channel

internal fun resolveJumpPad(cell: String, pickedPad: String, currentPad: String): String = when {
    pickedPad.isNotEmpty() -> pickedPad
    cell.equals("Enter", ignoreCase = true) -> "Spawn"
    currentPad.isNotEmpty() -> currentPad
    else -> "Left"
}

internal fun formatCompactNumber(value: Long): String {
    val abs = kotlin.math.abs(value)
    return when {
        abs >= 1_000_000_000L -> String.format(Locale.US, "%.1fB", value / 1_000_000_000.0)
        abs >= 1_000_000L -> String.format(Locale.US, "%.1fM", value / 1_000_000.0)
        abs >= 10_000L -> String.format(Locale.US, "%.1fk", value / 1_000.0)
        else -> String.format(Locale.US, "%,d", value)
    }
}

internal fun formatHpPair(cur: Long, max: Long): String =
    if (max > 0L) "${formatCompactNumber(cur)}/${formatCompactNumber(max)}" else formatCompactNumber(cur)

internal fun formatLocation(vitals: CockpitVitals): String {
    val parts = buildList {
        if (vitals.map.isNotEmpty()) add(vitals.map)
        if (vitals.cell.isNotEmpty()) {
            add(if (vitals.pad.isNotEmpty()) "${vitals.cell} (${vitals.pad})" else vitals.cell)
        }
        if (vitals.server.isNotEmpty()) add(vitals.server)
    }
    return parts.joinToString(" · ")
}

internal fun formatClassAndEconomy(vitals: CockpitVitals, streamer: Boolean): String {
    val parts = buildList {
        val cls = vitals.className?.takeIf { it.isNotEmpty() }
        if (cls != null) {
            add(if (vitals.classRank > 0L) "$cls R${vitals.classRank}" else cls)
        }
        if (vitals.level > 0L) add("Lv ${vitals.level}")
        if (!streamer) {
            vitals.gold?.let { add("${formatCompactNumber(it)}g") }
            vitals.coins?.let { add("${formatCompactNumber(it)} AC") }
        }
    }
    return parts.joinToString(" · ")
}

private fun CockpitTone.color(): Color = when (this) {
    CockpitTone.MUTED -> Turu.Muted
    CockpitTone.SUCCESS -> Turu.Success
    CockpitTone.WARNING -> Turu.Warning
    CockpitTone.DANGER -> Turu.Danger
}

private fun TextStyle.tabular(): TextStyle = copy(fontFeatureSettings = "tnum")

private fun hpBarColor(stage: CockpitStage, hp: Long, hpMax: Long): Color {
    if (stage == CockpitStage.DEAD || (hpMax > 0L && hp <= 0L)) return Turu.Danger
    if (hpMax <= 0L) return Turu.Success
    val frac = hp.toFloat() / hpMax.toFloat()
    return when {
        frac <= 0.25f -> Turu.Danger
        frac <= 0.50f -> Turu.Warning
        else -> Turu.Success
    }
}

private fun barFraction(cur: Long, max: Long): Float =
    if (max <= 0L) 0f else (cur.toFloat() / max.toFloat()).coerceIn(0f, 1f)

/**
 * Landscape-first Headless Live Cockpit shown behind the rail and side panel whenever the active
 * tab runs in Headless Ruffle (`Headless · Standard`) or Headless Lite (`Headless · Lite`).
 */
@Composable
fun HeadlessCockpit(
    tab: ShellTab,
    panel: HeadlessCockpitPanel,
    panelOpen: Boolean,
    startPadding: Dp,
    endPadding: Dp,
    onOpenPage: (Page) -> Unit,
    onStartAgain: (Int) -> Unit,
) {
    LaunchedEffect(panel.error) {
        if (panel.error != null) {
            delay(CLIENT_ERROR_TTL_MS)
            panel.clearError()
        }
    }
    LaunchedEffect(panel.view?.streamer) {
        if (panel.view?.streamer == true) panel.clearError()
    }
    HeadlessCockpitContent(
        tab = tab,
        view = panel.view,
        pane = panel.activePane,
        panelOpen = panelOpen,
        clientError = visibleClientError(panel.error, panel.view?.outcome, panel.view?.streamer == true),
        startPadding = startPadding,
        endPadding = endPadding,
        onSelectPane = panel::selectPane,
        onAct = panel::act,
        onOpenPage = onOpenPage,
        onStartAgain = onStartAgain,
    )
}

/**
 * Pure renderer for the Headless Live Cockpit, driven directly by a [HeadlessCockpitView] snapshot
 * so live slots, previews, and UI checks render the exact same screen.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun HeadlessCockpitContent(
    tab: ShellTab,
    view: HeadlessCockpitView?,
    pane: CockpitPane,
    panelOpen: Boolean,
    clientError: String?,
    startPadding: Dp,
    endPadding: Dp,
    onSelectPane: (CockpitPane) -> Unit,
    onAct: (HeadlessCockpitAct, () -> Unit) -> Unit,
    onOpenPage: (Page) -> Unit,
    onStartAgain: (Int) -> Unit,
) {
    val imeVisible = WindowInsets.isImeVisible

    key(tab.id, tab.api) {
        var moveMap by remember { mutableStateOf("") }
        var moveCell by remember { mutableStateOf("") }
        var movePad by remember { mutableStateOf("") }
        var lastMap by remember { mutableStateOf("") }
        var mapFieldFocused by remember { mutableStateOf(false) }

        var chatChannel by remember { mutableStateOf("zone") }
        var chatTo by remember { mutableStateOf("") }
        var chatText by remember { mutableStateOf("") }
        val questRewards = remember { mutableStateMapOf<Long, Long>() }

        var confirm by remember { mutableStateOf<CockpitConfirm?>(null) }
        var confirmReady by remember { mutableStateOf(false) }
        var wasInGame by remember { mutableStateOf(false) }
        var lastStreamer by remember { mutableStateOf(false) }

        LaunchedEffect(confirm) {
            val current = confirm
            if (current == null) {
                confirmReady = false
            } else {
                val elapsed = SystemClock.uptimeMillis() - current.askedAtMs
                val waitMs = (CONFIRM_GUARD_MS - elapsed).coerceAtLeast(0L)
                confirmReady = waitMs == 0L
                if (waitMs > 0L) {
                    delay(waitMs)
                    confirmReady = true
                }
            }
        }

        // Clear session-scoped drafts when leaving game; scrub sensitive drafts when Streamer Mode turns on.
        val inGame = view?.vitals != null
        LaunchedEffect(inGame) {
            if (!inGame && wasInGame) {
                confirm = null
                moveMap = ""
                moveCell = ""
                movePad = ""
                lastMap = ""
                mapFieldFocused = false
                chatChannel = "zone"
                chatTo = ""
                chatText = ""
                questRewards.clear()
            }
            wasInGame = inGame
        }

        val streamer = view?.streamer == true
        LaunchedEffect(streamer) {
            if (streamer && !lastStreamer) {
                moveMap = ""
                chatTo = ""
                chatText = ""
            }
            lastStreamer = streamer
        }

        // Keep cell/pad drafts aligned with the current map and clear stale confirmations.
        LaunchedEffect(view, pane) {
            val v = view ?: return@LaunchedEffect
            val vitals = v.vitals
            if (vitals != null) {
                if (vitals.map.isNotEmpty() && vitals.map != lastMap) {
                    lastMap = vitals.map
                    moveCell = ""
                    movePad = ""
                }
                if (moveCell.isNotEmpty() && v.combat.cells.isNotEmpty() && moveCell !in v.combat.cells) {
                    moveCell = ""
                }
            }
            val optsVisible = pane == CockpitPane.VAULT
            val c = confirm
            when {
                c is CockpitConfirm.StopScript && v.script.stop?.enabled != true -> confirm = null
                c is CockpitConfirm.LogOut && !v.canLogOut -> confirm = null
                c is CockpitConfirm.PublicRoomsOff && (!optsVisible || v.options.toggles.any { it.key == "private_rooms" && !it.on }) -> {
                    confirm = null
                }
                c is CockpitConfirm.EquipLoadout && (
                    !optsVisible ||
                        v.options.equipping ||
                        v.options.scriptRunningName == null ||
                        v.options.loadouts.none { it.id == c.id }
                    ) -> confirm = null
            }
        }

        // Reset map focus flag whenever leaving Overview so the header cannot stay collapsed.
        LaunchedEffect(pane) {
            if (pane != CockpitPane.OVERVIEW) mapFieldFocused = false
        }

        // Dismiss obscured confirmations when the side panel opens so Back stays owned by TabPanel.
        LaunchedEffect(panelOpen) {
            if (panelOpen) confirm = null
        }

        BackHandler(enabled = confirm != null && !panelOpen) { confirm = null }

        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(Turu.Panel)
                .padding(start = startPadding, end = endPadding)
                .imePadding(),
        ) {
            when {
                view == null -> ConnectingCard(
                    tab = tab,
                    error = clientError,
                    onOpenPage = onOpenPage,
                    onStartAgain = { onStartAgain(tab.id) },
                    onShowGame = { onAct(HeadlessCockpitAct.show_game) {} },
                )
                view.vitals == null -> RecoveryCard(
                    view = view,
                    clientError = clientError,
                    onAct = { action -> onAct(action) {} },
                    onOpenPage = onOpenPage,
                )
                else -> {
                    val vitals = view.vitals
                    val headerCollapsed = shouldCollapseHeaderForIme(imeVisible, pane, mapFieldFocused)
                    val moveTyping = imeVisible && pane == CockpitPane.OVERVIEW && mapFieldFocused
                    BoxWithConstraints(Modifier.fillMaxSize()) {
                        val headerShowsShowGame = maxWidth >= 820.dp
                        val compactMoveRow = maxWidth < 520.dp
                        val compactWhisperRow = maxWidth < 520.dp
                        val maxHeaderHeight = (maxHeight * 0.45f).coerceAtLeast(120.dp)
                        Column(
                            modifier = Modifier
                                .fillMaxSize()
                                .padding(horizontal = 10.dp, vertical = 8.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            if (!headerCollapsed) {
                                PinnedHeader(
                                    view = view,
                                    vitals = vitals,
                                    showGameInHeader = headerShowsShowGame,
                                    maxHeaderHeight = maxHeaderHeight,
                                    confirm = confirm,
                                    confirmReady = confirmReady,
                                    clientError = clientError,
                                    onAskConfirm = { confirm = it },
                                    onDismissConfirm = { confirm = null },
                                    onAct = { action -> onAct(action) {} },
                                    onOpenPage = onOpenPage,
                                    onJumpToLog = { onSelectPane(CockpitPane.LOG) },
                                )
                                CockpitSwitcher(
                                    view = view,
                                    selected = pane,
                                    onSelect = onSelectPane,
                                )
                            }
                            Surface(
                                color = Turu.Card,
                                shape = MaterialTheme.shapes.medium,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .weight(1f)
                                    .border(1.dp, Turu.Edge, MaterialTheme.shapes.medium),
                            ) {
                                when (pane) {
                                    CockpitPane.OVERVIEW -> OverviewPane(
                                        view = view,
                                        vitals = vitals,
                                        showGameInOverview = !headerShowsShowGame,
                                        compactMoveRow = compactMoveRow,
                                        moveMap = moveMap,
                                        moveCell = moveCell,
                                        movePad = movePad,
                                        moveTyping = moveTyping,
                                        inlineError = clientError.takeIf { headerCollapsed },
                                        onMoveMapChange = { moveMap = it },
                                        onMoveMapFocus = { mapFieldFocused = it },
                                        onMoveCellChange = { moveCell = it },
                                        onMovePadChange = { movePad = it },
                                        onJoinMap = {
                                            val sentDraft = moveMap
                                            val target = sentDraft.trim()
                                            if (target.isNotEmpty()) {
                                                onAct(
                                                    HeadlessCockpitAct.join_map(CockpitJoinReq(target, "", "")),
                                                ) { if (view.streamer && moveMap == sentDraft) moveMap = "" }
                                            }
                                        },
                                        onAct = { action -> onAct(action) {} },
                                        onAskLogOut = { confirm = CockpitConfirm.LogOut(SystemClock.uptimeMillis()) },
                                        onOpenPage = onOpenPage,
                                    )
                                    CockpitPane.COMBAT -> CombatPane(
                                        view = view,
                                        vitals = vitals,
                                        onAct = { action -> onAct(action) {} },
                                    )
                                    CockpitPane.LOG -> LogPane(
                                        view = view,
                                        onFullLogs = { onOpenPage(Page.Logs) },
                                    )
                                    CockpitPane.CHAT -> ChatPane(
                                        view = view,
                                        channel = chatChannel,
                                        to = chatTo,
                                        text = chatText,
                                        compactWhisperRow = compactWhisperRow,
                                        inlineError = clientError.takeIf { headerCollapsed },
                                        onChannelChange = { chatChannel = it },
                                        onToChange = { chatTo = it },
                                        onTextChange = { chatText = it },
                                        onSend = {
                                            val isWhisper = chatChannel == "whisper"
                                            val sentText = chatText
                                            val trimmedText = sentText.trim()
                                            val trimmedTo = chatTo.trim()
                                            if (trimmedText.isNotEmpty() && (!isWhisper || trimmedTo.isNotEmpty())) {
                                                onAct(
                                                    HeadlessCockpitAct.send_chat(
                                                        CockpitChatReq(
                                                            channel = sanitizeChannelForSend(chatChannel),
                                                            to = trimmedTo.takeIf { isWhisper },
                                                            text = sentText,
                                                        ),
                                                    ),
                                                ) { if (chatText == sentText) chatText = "" }
                                            }
                                        },
                                    )
                                    CockpitPane.VAULT, CockpitPane.OPTIONS -> VaultAndOptionsPane(
                                        view = view,
                                        questRewards = questRewards,
                                        confirm = confirm,
                                        confirmReady = confirmReady,
                                        onPickReward = { questId, rewardId -> questRewards[questId] = rewardId },
                                        onAskConfirm = { confirm = it },
                                        onDismissConfirm = { confirm = null },
                                        onAct = { action -> onAct(action) {} },
                                        onOpenPage = onOpenPage,
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

// -----------------------------------------------------------------------------------------------
// Connecting / Fallback state (before first HeadlessCockpitView arrives)
// -----------------------------------------------------------------------------------------------

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ConnectingCard(
    tab: ShellTab,
    error: String?,
    onOpenPage: (Page) -> Unit,
    onStartAgain: () -> Unit,
    onShowGame: () -> Unit,
) {
    val protocol = tab.mode == SlotMode.PROTOCOL
    val statusText = when {
        tab.held != null -> "Closed for memory"
        tab.down != null -> "Starting…"
        tab.game == "relogging" -> "Logging in…"
        tab.dropped -> "Disconnected"
        else -> "Connecting…"
    }
    val statusColor = when {
        tab.held != null || tab.dropped -> Turu.Danger
        tab.game == "relogging" -> Turu.Warning
        else -> Turu.Muted
    }
    Box(
        modifier = Modifier
            .fillMaxSize()
            .padding(16.dp),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            color = Turu.Card,
            shape = MaterialTheme.shapes.large,
            modifier = Modifier
                .widthIn(max = 460.dp)
                .border(1.dp, Turu.Edge, MaterialTheme.shapes.large),
        ) {
            Column(
                modifier = Modifier
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp, vertical = 18.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = if (protocol) RailIcons.Protocol else RailIcons.MonitorOff,
                    contentDescription = null,
                    tint = Turu.Muted,
                    modifier = Modifier.size(30.dp),
                )
                Text(
                    text = tab.label.ifEmpty { if (protocol) "Headless Lite" else "Headless Mode" },
                    style = MaterialTheme.typography.titleMedium,
                    color = Turu.Text,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (tab.held == null && !tab.dropped) {
                        CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp, color = statusColor)
                    } else {
                        StatusDot(statusColor)
                    }
                    Text(statusText, style = MaterialTheme.typography.bodyMedium, color = statusColor)
                }
                BackendPill(if (protocol) "Headless · Lite" else "Headless · Standard")
                tab.held?.let { heldReason ->
                    Text(
                        text = heldReason,
                        style = MaterialTheme.typography.bodySmall,
                        color = Turu.Muted,
                        textAlign = TextAlign.Center,
                    )
                }
                error?.let { err ->
                    Text(
                        text = err,
                        style = MaterialTheme.typography.bodySmall,
                        color = Turu.Danger,
                        textAlign = TextAlign.Center,
                    )
                }
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.padding(top = 4.dp),
                ) {
                    if (tab.held != null) {
                        Button(
                            onClick = onStartAgain,
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text("Start again") }
                    }
                    OutlinedButton(
                        onClick = { onOpenPage(Page.Search) },
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Change script…") }
                    OutlinedButton(
                        onClick = { onOpenPage(Page.Scripts) },
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Scripts") }
                    OutlinedButton(
                        onClick = { onOpenPage(Page.Logs) },
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Logs") }
                    if (!protocol && tab.api != null) {
                        OutlinedButton(
                            onClick = onShowGame,
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text("Show game") }
                    }
                }
            }
        }
    }
}

// -----------------------------------------------------------------------------------------------
// Mode 1: Logged Out / Disconnected / Starting Recovery Card
// -----------------------------------------------------------------------------------------------

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun RecoveryCard(
    view: HeadlessCockpitView,
    clientError: String?,
    onAct: (HeadlessCockpitAct) -> Unit,
    onOpenPage: (Page) -> Unit,
) {
    val protocol = view.backend == CockpitBackend.LITE
    val statusColor = view.statusTint.color()
    val loginLabel = when {
        view.loggingIn -> "Logging in…"
        view.stage == CockpitStage.DISCONNECTED -> "Log in again"
        else -> "Log in"
    }
    Box(
        modifier = Modifier
            .fillMaxSize()
            .padding(16.dp),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            color = Turu.Card,
            shape = MaterialTheme.shapes.large,
            modifier = Modifier
                .widthIn(max = 520.dp)
                .border(1.dp, Turu.Edge, MaterialTheme.shapes.large),
        ) {
            Column(
                modifier = Modifier
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp, vertical = 16.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = if (protocol) RailIcons.Protocol else RailIcons.MonitorOff,
                    contentDescription = null,
                    tint = Turu.Muted,
                    modifier = Modifier.size(30.dp),
                )
                Text(
                    text = view.title,
                    style = MaterialTheme.typography.titleMedium,
                    color = Turu.Text,
                    textAlign = TextAlign.Center,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (view.loggingIn || view.stage == CockpitStage.STARTING) {
                        CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp, color = statusColor)
                    } else {
                        StatusDot(statusColor)
                    }
                    Text(
                        text = view.statusText,
                        style = MaterialTheme.typography.bodyMedium,
                        color = if (view.statusTint == CockpitTone.MUTED) Turu.Muted else statusColor,
                        textAlign = TextAlign.Center,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                BackendPill(view.backendLabel)

                view.waits?.let { waits ->
                    InlineBanner(
                        tint = Turu.Warning,
                        text = "Waiting for you: $waits",
                        actionLabel = if (waits == "Script Options") "Open" else null,
                        onAction = { onOpenPage(Page.ScriptOptions) },
                    )
                }

                view.errorBanner?.let { err ->
                    InlineBanner(
                        tint = Turu.Danger,
                        text = err,
                        actionLabel = "Logs",
                        onAction = { onOpenPage(Page.Logs) },
                    )
                } ?: view.lastLogLine?.let { last ->
                    Text(
                        text = last,
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        color = Turu.Muted,
                        textAlign = TextAlign.Center,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }

                view.outcome?.let { outcome ->
                    Text(
                        text = outcome.text,
                        style = MaterialTheme.typography.bodySmall,
                        color = outcome.tint.color(),
                        textAlign = TextAlign.Center,
                    )
                }
                clientError?.let { err ->
                    Text(
                        text = err,
                        style = MaterialTheme.typography.bodySmall,
                        color = Turu.Danger,
                        textAlign = TextAlign.Center,
                    )
                }

                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.padding(top = 4.dp),
                ) {
                    if (view.canLogIn || view.loggingIn) {
                        Button(
                            onClick = { onAct(HeadlessCockpitAct.log_in) },
                            enabled = view.canLogIn && !view.loggingIn,
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) {
                            if (view.loggingIn) {
                                CircularProgressIndicator(
                                    modifier = Modifier.size(16.dp),
                                    strokeWidth = 2.dp,
                                    color = MaterialTheme.colorScheme.onPrimary,
                                )
                                Spacer(Modifier.width(8.dp))
                            }
                            Text(loginLabel)
                        }
                    } else if (view.stage == CockpitStage.LOGGEDOUT || view.stage == CockpitStage.DISCONNECTED) {
                        Button(
                            onClick = {},
                            enabled = false,
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text(loginLabel) }
                    }
                    OutlinedButton(
                        onClick = { onOpenPage(Page.Search) },
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Change script…") }
                    OutlinedButton(
                        onClick = { onOpenPage(Page.Scripts) },
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Scripts") }
                    OutlinedButton(
                        onClick = { onOpenPage(Page.Logs) },
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Logs") }
                    if (view.canShowGame) {
                        OutlinedButton(
                            onClick = { onAct(HeadlessCockpitAct.show_game) },
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text("Show game") }
                    }
                }

                if (!view.canLogIn && !view.loggingIn &&
                    (view.stage == CockpitStage.LOGGEDOUT || view.stage == CockpitStage.DISCONNECTED)
                ) {
                    Text(
                        text = if (protocol) {
                            "Save an account in Accounts to log in automatically."
                        } else {
                            "Save an account in Accounts or tap Show game to log in."
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = Turu.Muted,
                        textAlign = TextAlign.Center,
                    )
                }
            }
        }
    }
}

// -----------------------------------------------------------------------------------------------
// Mode 2: In-Game Pinned Compact Vitals Header + 5-Segment ConnectedChoice Switcher
// -----------------------------------------------------------------------------------------------

@Composable
private fun PinnedHeader(
    view: HeadlessCockpitView,
    vitals: CockpitVitals,
    showGameInHeader: Boolean,
    maxHeaderHeight: Dp,
    confirm: CockpitConfirm?,
    confirmReady: Boolean,
    clientError: String?,
    onAskConfirm: (CockpitConfirm) -> Unit,
    onDismissConfirm: () -> Unit,
    onAct: (HeadlessCockpitAct) -> Unit,
    onOpenPage: (Page) -> Unit,
    onJumpToLog: () -> Unit,
) {
    val headerScroll = rememberScrollState()
    val headerConfirmActive = confirm is CockpitConfirm.StopScript || confirm is CockpitConfirm.LogOut
    val headerOutcome = view.outcome?.takeIf {
        it.area == CockpitOutcomeArea.SESSION || it.area == CockpitOutcomeArea.SCRIPT
    }
    LaunchedEffect(headerConfirmActive, confirm, headerOutcome, clientError, view.waits, view.errorBanner) {
        if (headerConfirmActive || headerOutcome != null || clientError != null) {
            headerScroll.animateScrollTo(headerScroll.maxValue)
        }
    }
    Surface(
        color = Turu.Card,
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(max = maxHeaderHeight)
            .border(1.dp, Turu.Edge, MaterialTheme.shapes.medium),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(headerScroll)
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            // Row 1: Identity + backend pill + status + contextual primary action + refresh.
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = if (view.backend == CockpitBackend.LITE) RailIcons.Protocol else RailIcons.MonitorOff,
                    contentDescription = null,
                    tint = Turu.Muted,
                    modifier = Modifier.size(18.dp),
                )
                Column(Modifier.weight(1f)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = view.title,
                            style = MaterialTheme.typography.titleSmall,
                            color = Turu.Text,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.widthIn(max = 180.dp),
                        )
                        BackendPill(view.backendShort)
                        StatusDot(view.statusTint.color())
                        Text(
                            text = view.statusText,
                            style = MaterialTheme.typography.bodySmall,
                            color = if (view.statusTint == CockpitTone.MUTED) Turu.Muted else view.statusTint.color(),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                    }
                    val location = formatLocation(vitals)
                    val economy = formatClassAndEconomy(vitals, view.streamer)
                    val meta = listOf(location, economy).filter { it.isNotEmpty() }.joinToString(" · ")
                    if (meta.isNotEmpty()) {
                        Text(
                            text = meta,
                            style = MaterialTheme.typography.labelSmall.tabular(),
                            color = Turu.Muted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }

                HeaderPrimaryActions(
                    view = view,
                    showGameInHeader = showGameInHeader,
                    onAct = onAct,
                    onAskStop = { onAskConfirm(CockpitConfirm.StopScript(SystemClock.uptimeMillis())) },
                    onOpenSearch = { onOpenPage(Page.Search) },
                )
            }

            // Row 2: Compact HP, MP, and Target micro-bars.
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val hpColor = hpBarColor(view.stage, vitals.hp, vitals.hpMax)
                val hpLabel = if (view.stage == CockpitStage.DEAD || (vitals.hpMax > 0L && vitals.hp <= 0L)) {
                    "DEAD"
                } else {
                    formatHpPair(vitals.hp, vitals.hpMax)
                }
                VitalMicroBar(
                    label = "HP",
                    valueText = hpLabel,
                    fraction = if (view.stage == CockpitStage.DEAD) 0f else barFraction(vitals.hp, vitals.hpMax),
                    fillColor = hpColor,
                    valueColor = if (view.stage == CockpitStage.DEAD) Turu.Danger else Turu.Text,
                    modifier = Modifier.weight(1f),
                )
                VitalMicroBar(
                    label = "MP",
                    valueText = formatHpPair(vitals.mp, vitals.mpMax),
                    fraction = barFraction(vitals.mp, vitals.mpMax),
                    fillColor = Turu.Blue,
                    valueColor = Turu.Text,
                    modifier = Modifier.weight(0.9f),
                )
                val target = vitals.target
                if (target != null) {
                    VitalMicroBar(
                        label = target.name,
                        valueText = formatHpPair(target.hp, target.hpMax),
                        fraction = barFraction(target.hp, target.hpMax),
                        fillColor = Turu.Danger,
                        valueColor = Turu.Text,
                        modifier = Modifier.weight(1.25f),
                    )
                } else {
                    VitalMicroBar(
                        label = "Target",
                        valueText = "None",
                        fraction = 0f,
                        fillColor = Turu.Edge,
                        valueColor = Turu.Muted,
                        modifier = Modifier.weight(1.25f),
                    )
                }
            }

            // Inline confirmations inside header (zero blocking modals).
            when (confirm) {
                is CockpitConfirm.StopScript -> {
                    val prompt = view.script.name?.let { "Stop running script \"$it\"?" } ?: "Stop the running script?"
                    InlineConfirmStrip(
                        tint = Turu.Danger,
                        text = prompt,
                        confirmLabel = "Stop script",
                        cancelLabel = "Cancel",
                        confirmEnabled = confirmReady,
                        onConfirm = {
                            onDismissConfirm()
                            onAct(HeadlessCockpitAct.script_stop)
                        },
                        onCancel = onDismissConfirm,
                    )
                }
                is CockpitConfirm.LogOut -> {
                    InlineConfirmStrip(
                        tint = Turu.Danger,
                        text = "Log out of this session? Any running script will stop.",
                        confirmLabel = "Log out",
                        cancelLabel = "Cancel",
                        confirmEnabled = confirmReady,
                        onConfirm = {
                            onDismissConfirm()
                            onAct(HeadlessCockpitAct.log_out)
                        },
                        onCancel = onDismissConfirm,
                    )
                }
                else -> {}
            }

            // Waiting prompt banner & script error banner.
            view.waits?.let { waits ->
                InlineBanner(
                    tint = Turu.Warning,
                    text = "Waiting for you: $waits",
                    actionLabel = if (waits == "Script Options") "Open" else null,
                    onAction = { onOpenPage(Page.ScriptOptions) },
                )
            }
            view.errorBanner?.let { err ->
                InlineBanner(
                    tint = Turu.Danger,
                    text = err,
                    actionLabel = "View Log",
                    onAction = onJumpToLog,
                )
            }

            // Inline session/script outcome, local transport error, or disabled script reason.
            val disabledScriptReason = listOfNotNull(
                view.script.forceStop,
                view.script.stop,
                view.script.pause,
                view.script.start,
            ).firstOrNull { !it.enabled && it.reason.isNotEmpty() }?.reason
            if (headerOutcome != null) {
                OutcomeLine(headerOutcome)
            }
            if (clientError != null) {
                Text(
                    text = clientError,
                    style = MaterialTheme.typography.bodySmall,
                    color = Turu.Danger,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (headerOutcome == null && clientError == null && disabledScriptReason != null) {
                Text(
                    text = disabledScriptReason,
                    style = MaterialTheme.typography.bodySmall,
                    color = Turu.Muted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
private fun HeaderPrimaryActions(
    view: HeadlessCockpitView,
    showGameInHeader: Boolean,
    onAct: (HeadlessCockpitAct) -> Unit,
    onAskStop: () -> Unit,
    onOpenSearch: () -> Unit,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        val forceStop = view.script.forceStop
        val stop = view.script.stop
        val pause = view.script.pause
        val start = view.script.start

        when {
            forceStop != null -> {
                Button(
                    onClick = { onAct(HeadlessCockpitAct.script_stop) },
                    enabled = forceStop.enabled,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = Turu.Danger,
                        contentColor = MaterialTheme.colorScheme.onError,
                    ),
                    contentPadding = PaddingValues(horizontal = 12.dp),
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("Force Stop", maxLines = 1) }
            }
            stop != null -> {
                if (pause != null) {
                    if (view.script.paused) {
                        Button(
                            onClick = { onAct(HeadlessCockpitAct.script_resume) },
                            enabled = pause.enabled,
                            contentPadding = PaddingValues(horizontal = 12.dp),
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text("Resume", maxLines = 1) }
                    } else {
                        FilledTonalButton(
                            onClick = { onAct(HeadlessCockpitAct.script_pause) },
                            enabled = pause.enabled,
                            contentPadding = PaddingValues(horizontal = 12.dp),
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text("Pause", maxLines = 1) }
                    }
                }
                Button(
                    onClick = onAskStop,
                    enabled = stop.enabled,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = Turu.Danger,
                        contentColor = MaterialTheme.colorScheme.onError,
                    ),
                    contentPadding = PaddingValues(horizontal = 12.dp),
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("Stop", maxLines = 1) }
            }
            start != null -> {
                Button(
                    onClick = { onAct(HeadlessCockpitAct.script_start) },
                    enabled = start.enabled,
                    contentPadding = PaddingValues(horizontal = 14.dp),
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("Start", maxLines = 1) }
            }
            else -> {
                FilledTonalButton(
                    onClick = onOpenSearch,
                    contentPadding = PaddingValues(horizontal = 12.dp),
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("Change script…", maxLines = 1) }
            }
        }

        if (showGameInHeader && view.canShowGame) {
            OutlinedButton(
                onClick = { onAct(HeadlessCockpitAct.show_game) },
                contentPadding = PaddingValues(horizontal = 10.dp),
                modifier = Modifier.heightIn(min = 48.dp),
            ) { Text("Show game", maxLines = 1) }
        }

        IconButton(
            onClick = { onAct(HeadlessCockpitAct.refresh) },
            enabled = !view.refreshing,
            modifier = Modifier.size(48.dp),
        ) {
            if (view.refreshing) {
                CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = Turu.Accent)
            } else {
                Icon(Icons.Rounded.Refresh, contentDescription = "Refresh cockpit", tint = Turu.Muted)
            }
        }
    }
}

@Composable
private fun CockpitSwitcher(
    view: HeadlessCockpitView,
    selected: CockpitPane,
    onSelect: (CockpitPane) -> Unit,
) {
    val unread = view.chat.unread.toInt()
    val vaultCount = view.vault.drops.size + view.vault.quests.count { it.completable }
    ConnectedChoice(
        options = ANDROID_COCKPIT_PANES,
        selected = normalizeAndroidPane(selected),
        onPick = onSelect,
        modifier = Modifier.fillMaxWidth(),
        description = { pane ->
            when (pane) {
                CockpitPane.OVERVIEW -> "Overview"
                CockpitPane.COMBAT -> "Combat"
                CockpitPane.LOG -> "Log"
                CockpitPane.CHAT -> if (unread > 0) "Chat, $unread unread" else "Chat"
                CockpitPane.VAULT, CockpitPane.OPTIONS ->
                    if (vaultCount > 0) "Vault and Options, $vaultCount pending" else "Vault and Options"
            }
        },
    ) { pane ->
        val label = when (pane) {
            CockpitPane.OVERVIEW -> "Overview"
            CockpitPane.COMBAT -> "Combat"
            CockpitPane.LOG -> "Log"
            CockpitPane.CHAT -> if (unread > 0) "Chat ($unread)" else "Chat"
            CockpitPane.VAULT, CockpitPane.OPTIONS ->
                if (vaultCount > 0) "Vault ($vaultCount)" else "Vault & Opts"
        }
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium.tabular(),
            maxLines = 1,
            softWrap = false,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

// -----------------------------------------------------------------------------------------------
// Pane 1: Overview (Session Controls + Telemetry + Quick Move)
// -----------------------------------------------------------------------------------------------

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun OverviewPane(
    view: HeadlessCockpitView,
    vitals: CockpitVitals,
    showGameInOverview: Boolean,
    compactMoveRow: Boolean,
    moveMap: String,
    moveCell: String,
    movePad: String,
    moveTyping: Boolean,
    inlineError: String?,
    onMoveMapChange: (String) -> Unit,
    onMoveMapFocus: (Boolean) -> Unit,
    onMoveCellChange: (String) -> Unit,
    onMovePadChange: (String) -> Unit,
    onJoinMap: () -> Unit,
    onAct: (HeadlessCockpitAct) -> Unit,
    onAskLogOut: () -> Unit,
    onOpenPage: (Page) -> Unit,
) {
    val scroll = rememberScrollState()
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(scroll)
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (!moveTyping) {
            // Session & script navigation controls.
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedButton(
                    onClick = { onOpenPage(Page.Search) },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("Change script…") }
                OutlinedButton(
                    onClick = { onOpenPage(Page.Scripts) },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("Scripts") }
                if (view.canRelog) {
                    val relogLabel = if (view.reloginServer.isNotEmpty()) {
                        "Relogin (${view.reloginServer})"
                    } else {
                        "Relogin"
                    }
                    FilledTonalButton(
                        onClick = { onAct(HeadlessCockpitAct.relogin) },
                        enabled = !view.loggingIn,
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text(relogLabel, maxLines = 1, overflow = TextOverflow.Ellipsis) }
                }
                if (view.canLogOut) {
                    OutlinedButton(
                        onClick = onAskLogOut,
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Log out") }
                }
                if (showGameInOverview && view.canShowGame) {
                    OutlinedButton(
                        onClick = { onAct(HeadlessCockpitAct.show_game) },
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Show game") }
                }
                OutlinedButton(
                    onClick = { onOpenPage(Page.Stats) },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("Stats…") }
            }

            HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f))

            // Session telemetry counters and rates.
            val t = view.telemetry
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text("Session", style = MaterialTheme.typography.titleSmall, color = Turu.Text)
                Text(
                    text = t.runClock,
                    style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace).tabular(),
                    color = Turu.Accent,
                )
                view.script.name?.let { name ->
                    Text(
                        text = "· $name",
                        style = MaterialTheme.typography.bodySmall,
                        color = Turu.Muted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                }
            }
            val metrics = listOf(
                "Kills" to formatCompactNumber(t.kills.toLong()),
                "Drops" to formatCompactNumber(t.drops.toLong()),
                "Quests" to "${t.questsCompleted}/${t.questsAccepted}",
                "Deaths" to formatCompactNumber(t.deaths.toLong()),
                "Relogins" to formatCompactNumber(t.relogins.toLong()),
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                for ((label, value) in metrics) {
                    MetricTile(label, value, Modifier.weight(1f))
                }
            }
            val rates = buildList {
                t.killsPerHour?.let { add("$it kills") }
                t.goldPerHour?.let { add("$it gold") }
                t.xpPerHour?.let { add("$it XP") }
            }
            if (rates.isNotEmpty()) {
                Text(
                    text = rates.joinToString(" · "),
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace).tabular(),
                    color = Turu.Muted,
                )
            } else {
                view.script.lastRunText?.let { lastRun ->
                    Text(lastRun, style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
                }
            }

            HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f))
        }

        // Quick Move (kept at the same composition slot while typing so focus is never dropped).
        Text("Quick Move", style = MaterialTheme.typography.titleSmall, color = Turu.Text)
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OutlinedTextField(
                value = moveMap,
                onValueChange = onMoveMapChange,
                placeholder = { Text("map or map-room", maxLines = 1, overflow = TextOverflow.Ellipsis) },
                singleLine = true,
                shape = MaterialTheme.shapes.medium,
                colors = fieldColors(),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Go, autoCorrectEnabled = false),
                keyboardActions = KeyboardActions(onGo = { onJoinMap() }),
                modifier = Modifier
                    .weight(1f)
                    .onFocusChanged { onMoveMapFocus(it.isFocused) },
            )
            Button(
                onClick = onJoinMap,
                enabled = moveMap.isNotBlank(),
                modifier = Modifier.heightIn(min = 48.dp),
            ) { Text("Join") }
            if (!moveTyping && !compactMoveRow) {
                OutlinedButton(
                    onClick = { onAct(HeadlessCockpitAct.go_home) },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("House") }
                OutlinedButton(
                    onClick = { onAct(HeadlessCockpitAct.rest) },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("Rest") }
            }
        }
        if (!moveTyping && compactMoveRow) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(
                    onClick = { onAct(HeadlessCockpitAct.go_home) },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("House") }
                OutlinedButton(
                    onClick = { onAct(HeadlessCockpitAct.rest) },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("Rest") }
            }
        }

        if (!moveTyping) {
            val selectedCell = moveCell.ifEmpty { vitals.cell.ifEmpty { "Enter" } }
            val selectedPad = resolveJumpPad(selectedCell, movePad, vitals.pad)
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.weight(1f)) {
                    Picker(
                        label = "Cell",
                        value = selectedCell,
                        options = view.combat.cells.map { it to it },
                        loading = false,
                        empty = "No cells cached yet",
                        none = "Enter",
                        onPick = onMoveCellChange,
                    )
                }
                Box(Modifier.weight(0.85f)) {
                    Picker(
                        label = "Pad",
                        value = selectedPad,
                        options = view.combat.pads.map { it to it },
                        loading = false,
                        none = "Left",
                        onPick = onMovePadChange,
                    )
                }
                FilledTonalButton(
                    onClick = {
                        onAct(
                            HeadlessCockpitAct.jump_cell(
                                CockpitJumpReq(cell = selectedCell, pad = selectedPad),
                            ),
                        )
                    },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("Jump") }
            }
        }

        val moveOutcome = view.outcome?.takeIf { it.area == CockpitOutcomeArea.MOVE }
        if (moveOutcome != null) {
            OutcomeLine(moveOutcome)
        }
        if (inlineError != null) {
            Text(
                text = inlineError,
                style = MaterialTheme.typography.bodySmall,
                color = Turu.Danger,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

// -----------------------------------------------------------------------------------------------
// Pane 2: Combat & Skills (Auto Attack/Hunt, 1-5 Skill Bar, Cell Monsters)
// -----------------------------------------------------------------------------------------------

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun CombatPane(
    view: HeadlessCockpitView,
    vitals: CockpitVitals,
    onAct: (HeadlessCockpitAct) -> Unit,
) {
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item(key = "combat_actions") {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text("Combat & Skills", style = MaterialTheme.typography.titleSmall, color = Turu.Text)
                    StatePill(
                        text = if (vitals.inCombat) "In combat" else "Idle",
                        color = if (vitals.inCombat) Turu.Warning else Turu.Muted,
                    )
                    if (view.auto.running) {
                        view.auto.mode?.let { mode -> StatePill(mode, Turu.Success) }
                    }
                }
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (view.auto.running) {
                        Button(
                            onClick = { onAct(HeadlessCockpitAct.auto_stop) },
                            enabled = view.auto.stop.enabled,
                            colors = ButtonDefaults.buttonColors(
                                containerColor = Turu.Danger,
                                contentColor = MaterialTheme.colorScheme.onError,
                            ),
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text("Stop Auto") }
                    } else {
                        FilledTonalButton(
                            onClick = { onAct(HeadlessCockpitAct.auto_attack) },
                            enabled = view.auto.start.enabled,
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text("Auto Attack") }
                        FilledTonalButton(
                            onClick = { onAct(HeadlessCockpitAct.auto_hunt) },
                            enabled = view.auto.start.enabled,
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text("Auto Hunt") }
                    }
                    Button(
                        onClick = { onAct(HeadlessCockpitAct.attack_any) },
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Attack") }
                    OutlinedButton(
                        onClick = { onAct(HeadlessCockpitAct.cancel_target) },
                        enabled = vitals.target != null,
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Cancel") }
                    OutlinedButton(
                        onClick = { onAct(HeadlessCockpitAct.leave_combat) },
                        enabled = vitals.inCombat,
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Leave") }
                }
                if (!view.auto.running && !view.auto.start.enabled && view.auto.start.reason.isNotEmpty()) {
                    Text(view.auto.start.reason, style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
                }
            }
        }

        item(key = "skill_bar") {
            SkillBarRow(skills = view.combat.skills, onCast = { slot -> onAct(HeadlessCockpitAct.use_skill(slot)) })
        }

        view.outcome?.takeIf { it.area == CockpitOutcomeArea.COMBAT }?.let { outcome ->
            item(key = "combat_outcome") { OutcomeLine(outcome) }
        }

        item(key = "monsters_header") {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text("Cell monsters", style = MaterialTheme.typography.titleSmall, color = Turu.Text)
                CountChip(view.combat.monsters.size)
            }
        }

        when {
            !view.combat.loaded -> item(key = "monsters_loading") {
                Text("Loading cell monsters…", style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
            }
            view.combat.monsters.isEmpty() -> item(key = "monsters_empty") {
                Text("No monsters in this cell.", style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
            }
            else -> itemsIndexed(view.combat.monsters, key = { i, m -> "monster_${m.mapId}_$i" }) { _, monster ->
                MonsterRow(
                    monster = monster,
                    onClick = {
                        if (monster.alive) onAct(HeadlessCockpitAct.attack_monster(monster.mapId))
                    },
                )
            }
        }
    }
}

@Composable
private fun SkillBarRow(skills: List<CockpitSkill>, onCast: (Long) -> Unit) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(IntrinsicSize.Max),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        for (slotIdx in 1L..5L) {
            val skill = skills.firstOrNull { it.slot == slotIdx }
            val empty = skill == null || skill.empty
            val usable = skill?.usable == true && !empty
            val name = skill?.name?.takeIf { !empty && it.isNotEmpty() } ?: "Empty"
            val mana = skill?.mana ?: 0L
            val borderColor = if (usable) Turu.Edge else Turu.Edge.copy(alpha = 0.45f)
            val containerColor = if (empty) Turu.Inset else Turu.Panel
            val desc = if (empty) {
                "Skill slot $slotIdx, empty"
            } else {
                "Skill $slotIdx, $name, $mana mana"
            }
            Column(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxHeight()
                    .heightIn(min = 56.dp)
                    .clip(MaterialTheme.shapes.small)
                    .background(containerColor)
                    .border(1.dp, borderColor, MaterialTheme.shapes.small)
                    .clickable(enabled = !empty, role = Role.Button) { onCast(slotIdx) }
                    .clearAndSetSemantics { contentDescription = desc }
                    .padding(horizontal = 8.dp, vertical = 6.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "$slotIdx",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = if (usable) Turu.Accent else Turu.Muted,
                    )
                    if (!empty && mana > 0L) {
                        Text(
                            text = "${mana}m",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = Turu.Blue,
                        )
                    }
                }
                Text(
                    text = name,
                    style = MaterialTheme.typography.labelMedium,
                    color = if (usable) Turu.Text else Turu.Muted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
private fun MonsterRow(monster: CockpitMonster, onClick: () -> Unit) {
    val label = if (monster.level > 0L) "${monster.name} (Lv ${monster.level})" else monster.name
    val hpText = if (!monster.alive || (monster.hpMax > 0L && monster.hp <= 0L)) {
        "Dead"
    } else {
        formatHpPair(monster.hp, monster.hpMax)
    }
    val dotColor = when {
        !monster.alive -> Turu.Muted
        monster.targeted -> Turu.Danger
        else -> Turu.Warning
    }
    val borderColor = if (monster.targeted) Turu.Accent else Turu.Edge.copy(alpha = 0.5f)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(MaterialTheme.shapes.small)
            .background(if (monster.targeted) Turu.AccentTint else Turu.Inset)
            .border(1.dp, borderColor, MaterialTheme.shapes.small)
            .clickable(enabled = monster.alive, role = Role.Button, onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        StatusDot(dotColor)
        Text(
            text = label,
            style = MaterialTheme.typography.bodyMedium,
            color = if (monster.alive) Turu.Text else Turu.Muted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Box(
            modifier = Modifier
                .width(64.dp)
                .height(6.dp)
                .clip(CircleShape)
                .background(Turu.Track),
        ) {
            val frac = if (monster.alive) barFraction(monster.hp, monster.hpMax) else 0f
            if (frac > 0f) {
                Box(
                    modifier = Modifier
                        .fillMaxHeight()
                        .fillMaxWidth(frac)
                        .clip(CircleShape)
                        .background(Turu.Danger),
                )
            }
        }
        Text(
            text = hpText,
            style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace).tabular(),
            color = if (monster.alive) Turu.Text else Turu.Muted,
            maxLines = 1,
        )
    }
}

// -----------------------------------------------------------------------------------------------
// Pane 3: Live Script Log Tail
// -----------------------------------------------------------------------------------------------

/**
 * Keeps a [LazyColumn] pinned to its bottom across multi-line bursts and IME viewport resizes,
 * releasing the pin only when the user actually scrolls up and re-pinning when they scroll back
 * to the bottom or call the returned re-pin callback (e.g. upon sending a chat message).
 */
@Composable
private fun rememberStickToBottom(
    listState: LazyListState,
    itemCount: Int,
    lastSeq: ULong?,
): () -> Unit {
    var followBottom by remember { mutableStateOf(true) }
    var programmaticScrolls by remember { mutableStateOf(0) }
    val currentCount by rememberUpdatedState(itemCount)

    LaunchedEffect(listState) {
        var sawUserScroll = false
        snapshotFlow { listState.isScrollInProgress to listState.canScrollForward }
            .collect { (inProgress, canScrollForward) ->
                if (inProgress && programmaticScrolls == 0) {
                    sawUserScroll = true
                    if (canScrollForward) followBottom = false
                } else if (!inProgress && sawUserScroll) {
                    sawUserScroll = false
                    followBottom = !canScrollForward
                }
            }
    }

    LaunchedEffect(listState) {
        var lastHeight = listState.layoutInfo.viewportSize.height
        snapshotFlow { listState.layoutInfo.viewportSize.height }
            .collect { height ->
                if (height != lastHeight && height > 0) {
                    lastHeight = height
                    val count = currentCount
                    if (count > 0 && followBottom && !listState.isScrollInProgress) {
                        programmaticScrolls++
                        try {
                            listState.scrollToItem(count - 1, scrollOffset = 10_000)
                        } finally {
                            programmaticScrolls--
                        }
                    }
                }
            }
    }

    LaunchedEffect(lastSeq, itemCount, followBottom) {
        if (itemCount > 0 && followBottom && !listState.isScrollInProgress) {
            programmaticScrolls++
            try {
                listState.scrollToItem(itemCount - 1, scrollOffset = 10_000)
            } finally {
                programmaticScrolls--
            }
        }
    }

    return { followBottom = true }
}

@Composable
private fun LogPane(
    view: HeadlessCockpitView,
    onFullLogs: () -> Unit,
) {
    val listState = rememberLazyListState()
    rememberStickToBottom(
        listState = listState,
        itemCount = view.logs.size,
        lastSeq = view.logs.lastOrNull()?.seq,
    )
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(10.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "Script Log",
                style = MaterialTheme.typography.titleSmall,
                color = Turu.Text,
                modifier = Modifier.weight(1f),
            )
            OutlinedButton(
                onClick = onFullLogs,
                modifier = Modifier.heightIn(min = 48.dp),
            ) { Text("Full logs") }
        }
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .weight(1f)
                .clip(MaterialTheme.shapes.small)
                .background(Turu.Inset)
                .border(1.dp, Turu.Edge, MaterialTheme.shapes.small),
        ) {
            if (view.logs.isEmpty()) {
                Text(
                    text = "No script log lines yet. Start a script or open Full logs to inspect past runs.",
                    style = MaterialTheme.typography.bodySmall,
                    color = Turu.Muted,
                    modifier = Modifier.padding(12.dp),
                )
            } else {
                LazyColumn(
                    state = listState,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(10.dp),
                    verticalArrangement = Arrangement.spacedBy(3.dp),
                ) {
                    itemsIndexed(view.logs, key = { i, l -> "log_${l.seq}_$i" }) { _, line ->
                        val text = if (line.time.isEmpty()) line.text else "[${line.time}] ${line.text}"
                        SelectionContainer {
                            Text(
                                text = text,
                                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                                color = if (line.isError) Turu.Danger else Turu.Text,
                            )
                        }
                    }
                }
            }
        }
    }
}

// -----------------------------------------------------------------------------------------------
// Pane 4: Live In-Game Chat Feed & Composer
// -----------------------------------------------------------------------------------------------

@Composable
private fun ChatPane(
    view: HeadlessCockpitView,
    channel: String,
    to: String,
    text: String,
    compactWhisperRow: Boolean,
    inlineError: String?,
    onChannelChange: (String) -> Unit,
    onToChange: (String) -> Unit,
    onTextChange: (String) -> Unit,
    onSend: () -> Unit,
) {
    if (!view.chat.available) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(16.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = "In-game chat is unavailable on this connection until packets are flowing.",
                style = MaterialTheme.typography.bodyMedium,
                color = Turu.Muted,
                textAlign = TextAlign.Center,
            )
        }
        return
    }

    val listState = rememberLazyListState()
    val pinToBottom = rememberStickToBottom(
        listState = listState,
        itemCount = view.chat.lines.size,
        lastSeq = view.chat.lines.lastOrNull()?.seq,
    )

    val isWhisper = channel == "whisper"
    val twoRowWhisper = isWhisper && compactWhisperRow
    val canSend = text.isNotBlank() && (!isWhisper || to.isNotBlank())
    val triggerSend = {
        if (canSend) {
            pinToBottom()
            onSend()
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(10.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .weight(1f)
                .clip(MaterialTheme.shapes.small)
                .background(Turu.Inset)
                .border(1.dp, Turu.Edge, MaterialTheme.shapes.small),
        ) {
            if (view.chat.lines.isEmpty()) {
                Text(
                    text = "No chat messages yet in this session.",
                    style = MaterialTheme.typography.bodySmall,
                    color = Turu.Muted,
                    modifier = Modifier.padding(12.dp),
                )
            } else {
                LazyColumn(
                    state = listState,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(10.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    itemsIndexed(view.chat.lines, key = { i, l -> "chat_${l.seq}_$i" }) { _, line ->
                        SelectionContainer { ChatLineRow(line) }
                    }
                }
            }
        }

        val chatOutcome = view.outcome?.takeIf { it.area == CockpitOutcomeArea.CHAT }
        if (chatOutcome != null) {
            OutcomeLine(chatOutcome)
        }
        if (inlineError != null) {
            Text(
                text = inlineError,
                style = MaterialTheme.typography.bodySmall,
                color = Turu.Danger,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }

        if (twoRowWhisper) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                ChannelMenuButton(channel = channel, onSelect = onChannelChange)
                OutlinedTextField(
                    value = to,
                    onValueChange = onToChange,
                    placeholder = { Text("To player", maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    singleLine = true,
                    shape = MaterialTheme.shapes.medium,
                    colors = fieldColors(),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next, autoCorrectEnabled = false),
                    modifier = Modifier.weight(1f),
                )
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (!twoRowWhisper) {
                ChannelMenuButton(channel = channel, onSelect = onChannelChange)
                if (isWhisper) {
                    OutlinedTextField(
                        value = to,
                        onValueChange = onToChange,
                        placeholder = { Text("To player", maxLines = 1, overflow = TextOverflow.Ellipsis) },
                        singleLine = true,
                        shape = MaterialTheme.shapes.medium,
                        colors = fieldColors(),
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next, autoCorrectEnabled = false),
                        modifier = Modifier.width(132.dp),
                    )
                }
            }
            OutlinedTextField(
                value = text,
                onValueChange = onTextChange,
                placeholder = { Text("Message (/p, /g, /w name…)", maxLines = 1, overflow = TextOverflow.Ellipsis) },
                singleLine = true,
                shape = MaterialTheme.shapes.medium,
                colors = fieldColors(),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                keyboardActions = KeyboardActions(onSend = { triggerSend() }),
                modifier = Modifier.weight(1f),
            )
            Button(
                onClick = triggerSend,
                enabled = canSend,
                modifier = Modifier.heightIn(min = 48.dp),
            ) { Text("Send") }
        }
    }
}

@Composable
private fun ChannelMenuButton(channel: String, onSelect: (String) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    val label = when (channel) {
        "party" -> "Party"
        "guild" -> "Guild"
        "whisper" -> "Whisper"
        else -> "Zone"
    }
    Box {
        OutlinedButton(
            onClick = { expanded = true },
            contentPadding = PaddingValues(start = 12.dp, end = 6.dp),
            modifier = Modifier.heightIn(min = 48.dp),
        ) {
            Text(label, maxLines = 1)
            Icon(Icons.Rounded.ArrowDropDown, contentDescription = "Select chat channel", tint = Turu.Muted)
        }
        DropdownMenu(
            expanded = expanded,
            onDismissRequest = { expanded = false },
            containerColor = Turu.Card,
        ) {
            for ((key, title) in listOf(
                "zone" to "Zone",
                "party" to "Party",
                "guild" to "Guild",
                "whisper" to "Whisper",
            )) {
                DropdownMenuItem(
                    text = { Text(title) },
                    onClick = {
                        expanded = false
                        onSelect(key)
                    },
                )
            }
        }
    }
}

@Composable
private fun ChatLineRow(line: CockpitChatLine) {
    val (tag, tagColor) = when (line.region) {
        "party" -> "Party" to Turu.Blue
        "guild" -> "Guild" to Turu.Success
        "whisper" -> "Whisper" to Turu.Purple
        else -> "Zone" to Turu.Muted
    }
    val senderLabel = if (!line.to.isNullOrEmpty()) "${line.sender} -> ${line.to}" else line.sender
    val formatted = buildAnnotatedString {
        if (line.time.isNotEmpty()) {
            withStyle(SpanStyle(color = Turu.Muted, fontFamily = FontFamily.Monospace)) {
                append("${line.time} ")
            }
        }
        withStyle(SpanStyle(color = tagColor, fontWeight = FontWeight.Medium)) {
            append("[$tag] ")
        }
        withStyle(SpanStyle(color = if (line.mine) Turu.Accent else Turu.Text, fontWeight = FontWeight.SemiBold)) {
            append("$senderLabel: ")
        }
        withStyle(SpanStyle(color = Turu.Text)) {
            append(line.text)
        }
    }
    Text(text = formatted, style = MaterialTheme.typography.bodySmall)
}

// -----------------------------------------------------------------------------------------------
// Pane 5: Vault & Options (Drops, Active Quests, Daily Switches, Class & Loadouts)
// -----------------------------------------------------------------------------------------------

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun VaultAndOptionsPane(
    view: HeadlessCockpitView,
    questRewards: Map<Long, Long>,
    confirm: CockpitConfirm?,
    confirmReady: Boolean,
    onPickReward: (Long, Long) -> Unit,
    onAskConfirm: (CockpitConfirm) -> Unit,
    onDismissConfirm: () -> Unit,
    onAct: (HeadlessCockpitAct) -> Unit,
    onOpenPage: (Page) -> Unit,
) {
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        // Quick links to deep editors.
        item(key = "vault_links") {
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedButton(
                    onClick = { onOpenPage(Page.CurrentDrops) },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("Current Drops") }
                OutlinedButton(
                    onClick = { onOpenPage(Page.GameOptions) },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("All options…") }
                OutlinedButton(
                    onClick = { onOpenPage(Page.Loadouts) },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("Loadouts…") }
            }
        }

        // Section 1: Pending Drops.
        item(key = "drops_header") {
            val hasDrops = view.vault.drops.isNotEmpty()
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                FlowRow(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                    itemVerticalAlignment = Alignment.CenterVertically,
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text("Pending Drops", style = MaterialTheme.typography.titleSmall, color = Turu.Text)
                        CountChip(view.vault.drops.size)
                    }
                    Button(
                        onClick = { onAct(HeadlessCockpitAct.pickup_all_drops) },
                        enabled = hasDrops,
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Pick up all") }
                    OutlinedButton(
                        onClick = { onAct(HeadlessCockpitAct.reject_all_drops) },
                        enabled = hasDrops,
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Reject all") }
                }
                view.outcome?.takeIf { it.area == CockpitOutcomeArea.DROPS }?.let { OutcomeLine(it) }
            }
        }

        if (view.vault.drops.isEmpty()) {
            item(key = "drops_empty") {
                Text("No pending drops.", style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
            }
        } else {
            itemsIndexed(view.vault.drops, key = { i, d -> "drop_${d.id}_$i" }) { _, drop ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 48.dp)
                        .clip(MaterialTheme.shapes.small)
                        .background(Turu.Inset)
                        .border(1.dp, Turu.Edge.copy(alpha = 0.5f), MaterialTheme.shapes.small)
                        .padding(start = 10.dp, end = 6.dp, top = 4.dp, bottom = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (drop.coins) StatePill("AC", Turu.Warning)
                    if (drop.refused) StatePill("Refused", Turu.Muted)
                    val title = if (drop.quantity > 1L) "${drop.name} ×${drop.quantity}" else drop.name
                    Text(
                        text = title,
                        style = MaterialTheme.typography.bodyMedium,
                        color = Turu.Text,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    FilledTonalButton(
                        onClick = { onAct(HeadlessCockpitAct.pickup_drop(drop.id)) },
                        contentPadding = PaddingValues(horizontal = 12.dp),
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Pick up") }
                }
            }
        }

        item(key = "divider_quests") { HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f)) }

        // Section 2: Active Quests.
        item(key = "quests_header") {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text("Active Quests", style = MaterialTheme.typography.titleSmall, color = Turu.Text)
                    CountChip(view.vault.quests.size)
                }
                view.outcome?.takeIf { it.area == CockpitOutcomeArea.QUESTS }?.let { OutcomeLine(it) }
            }
        }

        when {
            !view.vault.questsLoaded -> item(key = "quests_loading") {
                Text("Loading active quests…", style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
            }
            view.vault.quests.isEmpty() -> item(key = "quests_empty") {
                Text("No active quests.", style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
            }
            else -> itemsIndexed(view.vault.quests, key = { i, q -> "quest_${q.id}_$i" }) { _, quest ->
                QuestRow(
                    quest = quest,
                    selectedRewardId = questRewards[quest.id],
                    onPickReward = { rewardId -> onPickReward(quest.id, rewardId) },
                    onTurnIn = { rewardId ->
                        onAct(HeadlessCockpitAct.complete_quest(CockpitQuestCompleteReq(quest.id, rewardId)))
                    },
                )
            }
        }

        item(key = "divider_options") { HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f)) }

        // Section 3: Daily Game Options.
        item(key = "options_header") {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text("Daily Game Options", style = MaterialTheme.typography.titleSmall, color = Turu.Text)
                view.outcome?.takeIf { it.area == CockpitOutcomeArea.OPTIONS }?.let { OutcomeLine(it) }
            }
        }

        itemsIndexed(view.options.toggles, key = { i, t -> "opt_${t.key}_$i" }) { _, toggle ->
            OptionToggleCard(
                toggle = toggle,
                view = view,
                askingPublicRooms = toggle.warnOff && confirm is CockpitConfirm.PublicRoomsOff,
                confirmReady = confirmReady,
                onToggle = { nextOn ->
                    if (toggle.warnOff && !nextOn) {
                        onAskConfirm(CockpitConfirm.PublicRoomsOff(SystemClock.uptimeMillis()))
                    } else {
                        if (toggle.warnOff && nextOn && confirm is CockpitConfirm.PublicRoomsOff) {
                            onDismissConfirm()
                        }
                        onAct(HeadlessCockpitAct.set_option(CockpitOptionReq(toggle.key, nextOn, confirmed = false)))
                    }
                },
                onConfirmPublicRooms = {
                    onDismissConfirm()
                    onAct(HeadlessCockpitAct.set_option(CockpitOptionReq(toggle.key, on = false, confirmed = true)))
                },
                onCancelPublicRooms = onDismissConfirm,
            )
        }

        item(key = "divider_loadouts") { HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f)) }

        // Section 4: Class & Loadouts.
        item(key = "loadouts_header") {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text("Class & Loadouts", style = MaterialTheme.typography.titleSmall, color = Turu.Text)
                    view.options.equippedClass?.let { cls -> StatePill(cls, Turu.Text) }
                }
                view.outcome?.takeIf { it.area == CockpitOutcomeArea.LOADOUTS }?.let { OutcomeLine(it) }
            }
        }

        when {
            !view.options.loadoutsLoaded -> item(key = "loadouts_loading") {
                Text("Loading saved loadouts…", style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
            }
            view.options.loadouts.isEmpty() -> item(key = "loadouts_empty") {
                Text(
                    "No saved loadouts for this character. Open Loadouts… to save your current gear.",
                    style = MaterialTheme.typography.bodySmall,
                    color = Turu.Muted,
                )
            }
            else -> itemsIndexed(view.options.loadouts, key = { i, l -> "loadout_${l.id}_$i" }) { _, loadout ->
                val askingStop = (confirm as? CockpitConfirm.EquipLoadout)?.id == loadout.id
                LoadoutCard(
                    loadout = loadout,
                    equipping = view.options.equipping,
                    scriptRunningName = view.options.scriptRunningName,
                    askingStop = askingStop,
                    confirmReady = confirmReady,
                    onEquip = {
                        if (view.options.scriptRunningName != null) {
                            onAskConfirm(
                                CockpitConfirm.EquipLoadout(
                                    id = loadout.id,
                                    name = loadout.name,
                                    askedAtMs = SystemClock.uptimeMillis(),
                                ),
                            )
                        } else {
                            onAct(HeadlessCockpitAct.equip_loadout(CockpitEquipReq(loadout.id, stop = false)))
                        }
                    },
                    onConfirmStopAndEquip = {
                        onDismissConfirm()
                        onAct(HeadlessCockpitAct.equip_loadout(CockpitEquipReq(loadout.id, stop = true)))
                    },
                    onCancelStopAndEquip = onDismissConfirm,
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun QuestRow(
    quest: CockpitQuest,
    selectedRewardId: Long?,
    onPickReward: (Long) -> Unit,
    onTurnIn: (Long?) -> Unit,
) {
    val pickedId = if (quest.completable && quest.rewards.size > 1) {
        selectedRewardId?.takeIf { id -> quest.rewards.any { it.id == id } } ?: quest.rewards.first().id
    } else {
        null
    }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(MaterialTheme.shapes.small)
            .background(Turu.Inset)
            .border(1.dp, Turu.Edge.copy(alpha = 0.5f), MaterialTheme.shapes.small)
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(
            text = "${quest.name} (#${quest.id})",
            style = MaterialTheme.typography.bodyMedium,
            color = Turu.Text,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        if (quest.progress.isNotEmpty()) {
            Text(
                text = quest.progress,
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                color = if (quest.completable) Turu.Success else Turu.Muted,
            )
        }
        if (quest.completable) {
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
                itemVerticalAlignment = Alignment.CenterVertically,
            ) {
                if (pickedId != null) {
                    var menuOpen by remember(quest.id) { mutableStateOf(false) }
                    val pickedName = quest.rewards.firstOrNull { it.id == pickedId }?.name ?: "Reward"
                    Box {
                        OutlinedButton(
                            onClick = { menuOpen = true },
                            contentPadding = PaddingValues(start = 12.dp, end = 6.dp),
                            modifier = Modifier
                                .widthIn(max = 260.dp)
                                .heightIn(min = 48.dp),
                        ) {
                            Text(
                                text = pickedName,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false),
                            )
                            Icon(Icons.Rounded.ArrowDropDown, contentDescription = "Pick quest reward", tint = Turu.Muted)
                        }
                        DropdownMenu(
                            expanded = menuOpen,
                            onDismissRequest = { menuOpen = false },
                            containerColor = Turu.Card,
                        ) {
                            for (reward in quest.rewards) {
                                DropdownMenuItem(
                                    text = { Text(reward.name) },
                                    onClick = {
                                        menuOpen = false
                                        onPickReward(reward.id)
                                    },
                                )
                            }
                        }
                    }
                }
                Button(
                    onClick = { onTurnIn(pickedId) },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("Turn in") }
            }
        }
    }
}

@Composable
private fun OptionToggleCard(
    toggle: CockpitOption,
    view: HeadlessCockpitView,
    askingPublicRooms: Boolean,
    confirmReady: Boolean,
    onToggle: (Boolean) -> Unit,
    onConfirmPublicRooms: () -> Unit,
    onCancelPublicRooms: () -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(MaterialTheme.shapes.small)
            .background(Turu.Inset)
            .border(1.dp, Turu.Edge.copy(alpha = 0.5f), MaterialTheme.shapes.small)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(Modifier.weight(1f)) {
                Text(toggle.label, style = MaterialTheme.typography.bodyMedium, color = Turu.Text)
                if (toggle.description.isNotEmpty()) {
                    Text(toggle.description, style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
                }
            }
            Switch(checked = toggle.on, onCheckedChange = onToggle)
        }
        if (askingPublicRooms) {
            val warning = view.options.publicRoomsWarning
            InlineConfirmStrip(
                tint = Turu.Warning,
                text = "${warning.title} ${warning.text}",
                confirmLabel = warning.confirm,
                cancelLabel = warning.cancel,
                confirmEnabled = confirmReady,
                onConfirm = onConfirmPublicRooms,
                onCancel = onCancelPublicRooms,
            )
        }
    }
}

@Composable
private fun LoadoutCard(
    loadout: CockpitLoadout,
    equipping: Boolean,
    scriptRunningName: String?,
    askingStop: Boolean,
    confirmReady: Boolean,
    onEquip: () -> Unit,
    onConfirmStopAndEquip: () -> Unit,
    onCancelStopAndEquip: () -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(MaterialTheme.shapes.small)
            .background(Turu.Inset)
            .border(1.dp, Turu.Edge.copy(alpha = 0.5f), MaterialTheme.shapes.small)
            .padding(start = 10.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Text(
                    text = loadout.name,
                    style = MaterialTheme.typography.bodyMedium,
                    color = Turu.Text,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (loadout.source.isNotEmpty()) StatePill(loadout.source, Turu.Muted)
                    if (loadout.worn) StatePill("Worn", Turu.Success)
                    if (loadout.missingCount > 0u) StatePill("${loadout.missingCount} missing", Turu.Warning)
                }
            }
            FilledTonalButton(
                onClick = onEquip,
                enabled = !equipping,
                contentPadding = PaddingValues(horizontal = 12.dp),
                modifier = Modifier.heightIn(min = 48.dp),
            ) { Text(if (equipping) "Equipping…" else "Equip") }
        }
        if (askingStop) {
            val running = scriptRunningName ?: "the running script"
            InlineConfirmStrip(
                tint = Turu.Warning,
                text = "Stop $running & equip \"${loadout.name}\"?",
                confirmLabel = "Stop & equip",
                cancelLabel = "Cancel",
                confirmEnabled = confirmReady,
                onConfirm = onConfirmStopAndEquip,
                onCancel = onCancelStopAndEquip,
            )
        }
    }
}

// -----------------------------------------------------------------------------------------------
// Shared Cockpit Primitives
// -----------------------------------------------------------------------------------------------

@Composable
private fun StatusDot(color: Color) {
    Box(
        modifier = Modifier
            .size(8.dp)
            .clip(CircleShape)
            .background(color),
    )
}

@Composable
private fun BackendPill(text: String) {
    Text(
        text = text,
        style = MaterialTheme.typography.labelSmall,
        color = Turu.Muted,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = Modifier
            .clip(CircleShape)
            .background(Turu.Inset)
            .border(1.dp, Turu.Edge, CircleShape)
            .padding(horizontal = 8.dp, vertical = 2.dp),
    )
}

@Composable
private fun StatePill(text: String, color: Color) {
    Text(
        text = text,
        style = MaterialTheme.typography.labelSmall,
        color = color,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = Modifier
            .clip(CircleShape)
            .background(color.copy(alpha = 0.14f))
            .border(1.dp, color.copy(alpha = 0.4f), CircleShape)
            .padding(horizontal = 7.dp, vertical = 2.dp),
    )
}

@Composable
private fun CountChip(count: Int) {
    Text(
        text = "$count",
        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace).tabular(),
        color = Turu.Muted,
        modifier = Modifier
            .clip(CircleShape)
            .background(Turu.Inset)
            .border(1.dp, Turu.Edge, CircleShape)
            .padding(horizontal = 7.dp, vertical = 2.dp),
    )
}

@Composable
private fun MetricTile(label: String, value: String, modifier: Modifier = Modifier) {
    Column(
        modifier = modifier
            .clip(MaterialTheme.shapes.small)
            .background(Turu.Inset)
            .border(1.dp, Turu.Edge.copy(alpha = 0.7f), MaterialTheme.shapes.small)
            .padding(horizontal = 8.dp, vertical = 6.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = Turu.Muted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = value,
            style = MaterialTheme.typography.titleSmall.copy(fontFamily = FontFamily.Monospace).tabular(),
            color = Turu.Text,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun VitalMicroBar(
    label: String,
    valueText: String,
    fraction: Float,
    fillColor: Color,
    valueColor: Color,
    modifier: Modifier = Modifier,
) {
    Column(
        modifier = modifier,
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelSmall,
                color = Turu.Muted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            Spacer(Modifier.width(6.dp))
            Text(
                text = valueText,
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace).tabular(),
                color = valueColor,
                maxLines = 1,
            )
        }
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(6.dp)
                .clip(CircleShape)
                .background(Turu.Track),
        ) {
            if (fraction > 0f) {
                Box(
                    modifier = Modifier
                        .fillMaxHeight()
                        .fillMaxWidth(fraction.coerceIn(0f, 1f))
                        .clip(CircleShape)
                        .background(fillColor),
                )
            }
        }
    }
}

@Composable
private fun InlineBanner(
    tint: Color,
    text: String,
    actionLabel: String?,
    onAction: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(MaterialTheme.shapes.small)
            .background(tint.copy(alpha = 0.14f))
            .border(1.dp, tint.copy(alpha = 0.5f), MaterialTheme.shapes.small)
            .padding(start = 10.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        StatusDot(tint)
        Text(
            text = text,
            style = MaterialTheme.typography.bodySmall,
            color = Turu.Text,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier
                .weight(1f)
                .padding(vertical = 6.dp),
        )
        if (actionLabel != null) {
            TextButton(
                onClick = onAction,
                modifier = Modifier.heightIn(min = 48.dp),
            ) { Text(actionLabel, color = tint) }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun InlineConfirmStrip(
    tint: Color,
    text: String,
    confirmLabel: String,
    cancelLabel: String,
    confirmEnabled: Boolean,
    onConfirm: () -> Unit,
    onCancel: () -> Unit,
) {
    FlowRow(
        modifier = Modifier
            .fillMaxWidth()
            .clip(MaterialTheme.shapes.small)
            .background(tint.copy(alpha = 0.14f))
            .border(1.dp, tint.copy(alpha = 0.55f), MaterialTheme.shapes.small)
            .padding(horizontal = 10.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
        itemVerticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.bodySmall,
            color = Turu.Text,
            modifier = Modifier.padding(vertical = 4.dp),
        )
        Row(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Button(
                onClick = onConfirm,
                enabled = confirmEnabled,
                colors = ButtonDefaults.buttonColors(
                    containerColor = Turu.Danger,
                    contentColor = MaterialTheme.colorScheme.onError,
                ),
                modifier = Modifier
                    .heightIn(min = 48.dp)
                    .alpha(if (confirmEnabled) 1f else 0.7f),
            ) { Text(confirmLabel) }
            OutlinedButton(
                onClick = onCancel,
                modifier = Modifier.heightIn(min = 48.dp),
            ) { Text(cancelLabel) }
        }
    }
}

@Composable
private fun OutcomeLine(outcome: CockpitOutcome) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        StatusDot(outcome.tint.color())
        Text(
            text = outcome.text,
            style = MaterialTheme.typography.bodySmall,
            color = outcome.tint.color(),
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
