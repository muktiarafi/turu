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
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowDropDown
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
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
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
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
import com.muktiarafi.turu.models.CockpitEquippedSlot
import com.muktiarafi.turu.models.CockpitJoinReq
import com.muktiarafi.turu.models.CockpitJumpReq
import com.muktiarafi.turu.models.CockpitLayout
import com.muktiarafi.turu.models.CockpitLoadout
import com.muktiarafi.turu.models.CockpitLoadoutScope
import com.muktiarafi.turu.models.CockpitMonster
import com.muktiarafi.turu.models.CockpitOption
import com.muktiarafi.turu.models.CockpitOptionReq
import com.muktiarafi.turu.models.CockpitOutcome
import com.muktiarafi.turu.models.CockpitOutcomeArea
import com.muktiarafi.turu.models.CockpitPane
import com.muktiarafi.turu.models.CockpitPaneReq
import com.muktiarafi.turu.models.CockpitQuest
import com.muktiarafi.turu.models.CockpitQuestCompleteReq
import com.muktiarafi.turu.models.CockpitSaveLoadoutReq
import com.muktiarafi.turu.models.CockpitSkill
import com.muktiarafi.turu.models.CockpitStage
import com.muktiarafi.turu.models.CockpitTone
import com.muktiarafi.turu.models.CockpitVaultContainer
import com.muktiarafi.turu.models.CockpitVaultItem
import com.muktiarafi.turu.models.CockpitVaultItemReq
import com.muktiarafi.turu.models.CockpitVaultSearchReq
import com.muktiarafi.turu.models.CockpitVaultTab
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

/** From this width on, the status column stands beside the content; under it (split screen), above. */
private val BESIDE_MIN_WIDTH = 560.dp

/** A labelled field's outline starts this far under its top: buttons beside one line up with it. */
private val FIELD_LABEL_INSET = 8.dp

/**
 * The cockpit's tabs, all on one row: the model's `Vault` pane is four of them here, so a landscape
 * phone's height never goes to a second row of tabs.
 */
internal enum class CockpitTab(val label: String, val pane: CockpitPane, val vault: CockpitVaultTab? = null) {
    OVERVIEW("Overview", CockpitPane.OVERVIEW),
    COMBAT("Combat", CockpitPane.COMBAT),
    LOG("Log", CockpitPane.LOG),
    CHAT("Chat", CockpitPane.CHAT),
    DROPS("Drops", CockpitPane.VAULT, CockpitVaultTab.DROPSQUESTS),
    BAG("Bag", CockpitPane.VAULT, CockpitVaultTab.BAG),
    BANK("Bank", CockpitPane.VAULT, CockpitVaultTab.BANK),
    OPTIONS("Options", CockpitPane.VAULT, CockpitVaultTab.OPTIONS),
    ;

    companion object {
        fun of(pane: CockpitPane, vaultTab: CockpitVaultTab): CockpitTab {
            val shown = normalizeAndroidPane(pane)
            return entries.first { it.pane == shown && (it.vault == null || it.vault == vaultTab) }
        }
    }
}

internal enum class AndroidVaultCategory(val label: String) {
    ALL("All"),
    WEARABLE("Wearable"),
    CLASS("Class"),
    WEAPON("Weapon"),
    GEAR("Gear"),
    AC("AC"),
    EQUIPPED("Equipped"),
    ;

    fun matches(item: CockpitVaultItem): Boolean = when (this) {
        ALL -> true
        WEARABLE -> item.slot.isNotEmpty()
        CLASS -> item.slot == "Class"
        WEAPON -> item.slot == "Weapon"
        GEAR -> item.slot in setOf("Armor", "Helm", "Cape", "Pet", "Necklace", "Ground")
        AC -> item.ac
        EQUIPPED -> item.equipped
    }

    companion object {
        val BAG = entries
        val BANK = listOf(ALL, WEARABLE, CLASS, WEAPON, GEAR, AC)
        val BANK_PREVIEW = listOf(ALL, WEARABLE, CLASS, WEAPON, GEAR)
    }
}

internal fun vaultItemMatchesSearch(item: CockpitVaultItem, query: String): Boolean {
    val q = query.trim().lowercase(Locale.US)
    if (q.isEmpty()) return true
    if (item.name.lowercase(Locale.US).contains(q) ||
        item.category.lowercase(Locale.US).contains(q) ||
        item.enhancement.lowercase(Locale.US).contains(q) ||
        item.enhancementLabel.lowercase(Locale.US).contains(q)
    ) {
        return true
    }
    return q.toLongOrNull()?.let { it == item.id } == true
}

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
    var activeVaultTab by mutableStateOf(CockpitVaultTab.DROPSQUESTS)
        private set

    private val paneByTab = mutableMapOf<Int, CockpitPane>()
    private val vaultTabByTab = mutableMapOf<Int, CockpitVaultTab>()
    private var client: ModelClient? = null
    private var following: ShellTab? = null
    private val json = Json { ignoreUnknownKeys = true }

    /** Follows `tab` while it is the visible headless tab, or disconnects when `tab` is null. */
    fun follow(tab: ShellTab?, notifyLeave: Boolean = ModelClient.isShown()) {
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
            if (!sameSlot && notifyLeave) {
                previous.act(Api.headlessCockpit, HeadlessCockpitAct.set_visible(false))
            }
            previous.stop()
        }
        if (tab == null) {
            activePane = CockpitPane.OVERVIEW
            activeVaultTab = CockpitVaultTab.DROPSQUESTS
            return
        }
        val restored = paneByTab[tab.id] ?: CockpitPane.OVERVIEW
        val restoredVault = vaultTabByTab[tab.id] ?: CockpitVaultTab.DROPSQUESTS
        activePane = restored
        activeVaultTab = restoredVault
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
                created.act(Api.headlessCockpit, HeadlessCockpitAct.set_vault_tab(restoredVault))
            }
        }
    }

    /** Drops remembered panes for closed tabs so reused slot IDs start cleanly on Overview. */
    fun retainTabs(openTabIds: Set<Int>) {
        paneByTab.keys.retainAll(openTabIds)
        vaultTabByTab.keys.retainAll(openTabIds)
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

    /** Switches the active Vault sub-view (Drops & Quests, Bag, Bank, or Opts). */
    fun selectVaultTab(tab: CockpitVaultTab) {
        activeVaultTab = tab
        error = null
        following?.id?.let { vaultTabByTab[it] = tab }
        client?.act(Api.headlessCockpit, HeadlessCockpitAct.set_vault_tab(tab))
    }

    private fun syncActivePane() {
        val pane = activePane
        val vaultTab = activeVaultTab
        client?.act(Api.headlessCockpit, HeadlessCockpitAct.set_visible(true))
        client?.act(
            Api.headlessCockpit,
            HeadlessCockpitAct.set_pane(CockpitPaneReq(pane, CockpitLayout.NARROW)),
        )
        client?.act(Api.headlessCockpit, HeadlessCockpitAct.set_vault_tab(vaultTab))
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

    /** Tells the active headless slot that the cockpit went off screen so lazy Tier-2 pollers pause. */
    fun onBackground() {
        client?.act(Api.headlessCockpit, HeadlessCockpitAct.set_visible(false))
    }

    fun stop() {
        follow(null, notifyLeave = false)
    }
}

/** Pending inline confirmation (never a blocking system dialog). */
private sealed interface CockpitConfirm {
    val askedAtMs: Long

    data class StopScript(override val askedAtMs: Long) : CockpitConfirm
    data class LogOut(override val askedAtMs: Long) : CockpitConfirm
    data class PublicRoomsOff(override val askedAtMs: Long) : CockpitConfirm
    data class EquipLoadout(val id: String, val name: String, override val askedAtMs: Long) : CockpitConfirm
    data class EquipItem(
        val container: CockpitVaultContainer,
        val id: Long,
        val name: String,
        override val askedAtMs: Long,
    ) : CockpitConfirm
    data class MoveItem(
        val toBank: Boolean,
        val id: Long,
        val name: String,
        override val askedAtMs: Long,
    ) : CockpitConfirm
    data class LoadBank(override val askedAtMs: Long) : CockpitConfirm
    data class DepositAcMisc(override val askedAtMs: Long) : CockpitConfirm
    data class OverwriteLoadout(
        val name: String,
        val scope: CockpitLoadoutScope,
        override val askedAtMs: Long,
    ) : CockpitConfirm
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
    vaultFieldFocused: Boolean = false,
): Boolean = imeVisible && (
    pane == CockpitPane.CHAT ||
        (pane == CockpitPane.OVERVIEW && mapFieldFocused) ||
        ((pane == CockpitPane.VAULT || pane == CockpitPane.OPTIONS) && vaultFieldFocused)
    )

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
 *
 * A sideways phone is about 400 dp tall, so nothing but the tabs stands above the content: the
 * vitals and the run controls are a column of their own beside it ([StatusColumn]).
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
        vaultTab = panel.activeVaultTab,
        panelOpen = panelOpen,
        clientError = visibleClientError(panel.error, panel.view?.outcome, panel.view?.streamer == true),
        startPadding = startPadding,
        endPadding = endPadding,
        onSelectPane = panel::selectPane,
        onSelectVaultTab = panel::selectVaultTab,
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
    vaultTab: CockpitVaultTab,
    panelOpen: Boolean,
    clientError: String?,
    startPadding: Dp,
    endPadding: Dp,
    onSelectPane: (CockpitPane) -> Unit,
    onSelectVaultTab: (CockpitVaultTab) -> Unit,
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

        var bagSearch by remember { mutableStateOf("") }
        var bagCategory by remember { mutableStateOf(AndroidVaultCategory.ALL) }
        var bankSearch by remember { mutableStateOf("") }
        var bankCategory by remember { mutableStateOf(AndroidVaultCategory.ALL) }
        var saveLoadoutOpen by remember { mutableStateOf(false) }
        var saveLoadoutName by remember { mutableStateOf("") }
        var saveLoadoutScope by remember { mutableStateOf(CockpitLoadoutScope.ACCOUNT) }
        var seenLoadoutSaveSeq by remember { mutableStateOf(0UL) }
        var searchFieldFocused by remember { mutableStateOf(false) }
        var saveNameFocused by remember { mutableStateOf(false) }
        var serverOverwriteReady by remember { mutableStateOf(false) }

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

        LaunchedEffect(view?.vault?.pendingLoadoutOverwrite) {
            val ow = view?.vault?.pendingLoadoutOverwrite
            if (ow == null) {
                serverOverwriteReady = false
            } else {
                serverOverwriteReady = false
                delay(CONFIRM_GUARD_MS)
                serverOverwriteReady = true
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
                bagSearch = ""
                bagCategory = AndroidVaultCategory.ALL
                bankSearch = ""
                bankCategory = AndroidVaultCategory.ALL
                saveLoadoutOpen = false
                saveLoadoutName = ""
                saveLoadoutScope = CockpitLoadoutScope.ACCOUNT
                searchFieldFocused = false
                saveNameFocused = false
                onSelectVaultTab(CockpitVaultTab.DROPSQUESTS)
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
                saveLoadoutOpen = false
                saveLoadoutName = ""
                saveNameFocused = false
                bagSearch = ""
                bankSearch = ""
            }
            lastStreamer = streamer
        }

        // Keep cell/pad drafts aligned with the current map, close save form on a new save, and clear stale confirmations.
        LaunchedEffect(view, pane, vaultTab) {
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
            if (saveLoadoutOpen && v.vault.loadoutSaveSeq > seenLoadoutSaveSeq) {
                saveLoadoutOpen = false
                saveLoadoutName = ""
                saveNameFocused = false
                seenLoadoutSaveSeq = v.vault.loadoutSaveSeq
            }
            if (!v.vault.bankLoaded && bankCategory == AndroidVaultCategory.AC) {
                bankCategory = AndroidVaultCategory.ALL
            }
            val vaultOpen = pane == CockpitPane.VAULT || pane == CockpitPane.OPTIONS
            val optsVisible = vaultOpen && vaultTab == CockpitVaultTab.OPTIONS
            val bagVisible = vaultOpen && vaultTab == CockpitVaultTab.BAG
            val bankVisible = vaultOpen && vaultTab == CockpitVaultTab.BANK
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
                        v.vault.busy ||
                        v.options.scriptRunningName == null ||
                        v.options.loadouts.none { it.id == c.id }
                    ) -> confirm = null
                c is CockpitConfirm.EquipItem && (
                    v.vault.busy ||
                        v.options.scriptRunningName == null ||
                        (c.container == CockpitVaultContainer.BAG && !bagVisible) ||
                        (c.container == CockpitVaultContainer.BANK && !bankVisible)
                    ) -> confirm = null
                c is CockpitConfirm.MoveItem && (
                    v.vault.busy ||
                        v.options.scriptRunningName == null ||
                        (c.toBank && !bagVisible) ||
                        (!c.toBank && !bankVisible)
                    ) -> confirm = null
                c is CockpitConfirm.LoadBank && (
                    v.vault.busy || v.options.scriptRunningName == null || !bankVisible
                    ) -> confirm = null
                c is CockpitConfirm.DepositAcMisc && (
                    v.vault.busy || v.options.scriptRunningName == null || (!bagVisible && !bankVisible)
                    ) -> confirm = null
                c is CockpitConfirm.OverwriteLoadout && (!saveLoadoutOpen || (!bagVisible && !optsVisible)) -> {
                    confirm = null
                }
            }
        }

        // Reset focus flags whenever leaving their pane/sub-tab or closing the save form so the header cannot stay collapsed.
        LaunchedEffect(pane) {
            if (pane != CockpitPane.OVERVIEW) mapFieldFocused = false
            if (pane != CockpitPane.VAULT && pane != CockpitPane.OPTIONS) {
                searchFieldFocused = false
                saveNameFocused = false
            }
        }
        LaunchedEffect(vaultTab) {
            searchFieldFocused = false
            saveNameFocused = false
        }
        LaunchedEffect(saveLoadoutOpen, view?.vault?.pendingLoadoutOverwrite) {
            if (!saveLoadoutOpen && view?.vault?.pendingLoadoutOverwrite == null) {
                saveNameFocused = false
            }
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
                    val headerCollapsed = shouldCollapseHeaderForIme(
                        imeVisible,
                        pane,
                        mapFieldFocused,
                        searchFieldFocused || saveNameFocused,
                    )
                    val moveTyping = imeVisible && pane == CockpitPane.OVERVIEW && mapFieldFocused
                    BoxWithConstraints(Modifier.fillMaxSize()) {
                        val beside = maxWidth >= BESIDE_MIN_WIDTH
                        val statusWidth = (maxWidth * 0.32f).coerceIn(232.dp, 320.dp)
                        val contentWidth = if (beside) maxWidth - statusWidth else maxWidth
                        val compactMoveRow = contentWidth < 500.dp
                        val compactWhisperRow = contentWidth < 500.dp
                        // Room for a row's buttons beside its text, at the text size in use.
                        val wideRows = contentWidth / LocalDensity.current.fontScale >= 400.dp
                        // Five skills side by side need this much for their names not to break mid-word.
                        val skillsInOneRow = contentWidth / LocalDensity.current.fontScale >= 480.dp
                        val maxHeaderHeight = (maxHeight * 0.45f).coerceAtLeast(120.dp)
                        val content = @Composable { modifier: Modifier ->
                            Box(modifier) {
                                when (pane) {
                                    CockpitPane.OVERVIEW -> OverviewPane(
                                        view = view,
                                        vitals = vitals,
                                        compactMoveRow = compactMoveRow,
                                        moveMap = moveMap,
                                        moveCell = moveCell,
                                        movePad = movePad,
                                        moveTyping = moveTyping,
                                        inlineError = clientError.takeIf { headerCollapsed && !beside },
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
                                        skillsInOneRow = skillsInOneRow,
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
                                        inlineError = clientError.takeIf { headerCollapsed && !beside },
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
                                        vaultTab = vaultTab,
                                        wideRows = wideRows,
                                        searching = imeVisible && searchFieldFocused,
                                        bagSearch = bagSearch,
                                        bagCategory = bagCategory,
                                        bankSearch = bankSearch,
                                        bankCategory = bankCategory,
                                        saveLoadoutOpen = saveLoadoutOpen,
                                        saveLoadoutName = saveLoadoutName,
                                        saveLoadoutScope = saveLoadoutScope,
                                        serverOverwriteReady = serverOverwriteReady,
                                        inlineError = clientError.takeIf { headerCollapsed && !beside },
                                        questRewards = questRewards,
                                        confirm = confirm,
                                        confirmReady = confirmReady,
                                        onBagSearchChange = { bagSearch = it.take(128) },
                                        onBagCategoryChange = { bagCategory = it },
                                        onBankSearchChange = { bankSearch = it.take(128) },
                                        onBankCategoryChange = { bankCategory = it },
                                        onToggleSaveLoadout = {
                                            saveLoadoutOpen = !saveLoadoutOpen
                                            if (saveLoadoutOpen) {
                                                seenLoadoutSaveSeq = view.vault.loadoutSaveSeq
                                                if (saveLoadoutName.isBlank()) {
                                                    view.options.equippedClass?.let { saveLoadoutName = it }
                                                }
                                            } else {
                                                saveNameFocused = false
                                                confirm = null
                                                onAct(HeadlessCockpitAct.dismiss_loadout_overwrite) {}
                                            }
                                        },
                                        onCloseSaveLoadout = {
                                            saveLoadoutOpen = false
                                            saveNameFocused = false
                                            if (confirm is CockpitConfirm.OverwriteLoadout) confirm = null
                                            onAct(HeadlessCockpitAct.dismiss_loadout_overwrite) {}
                                        },
                                        onSaveLoadoutNameChange = { next ->
                                            val clamped = next.take(64)
                                            if (clamped != saveLoadoutName) {
                                                saveLoadoutName = clamped
                                                if (confirm is CockpitConfirm.OverwriteLoadout) confirm = null
                                                if (view.vault.pendingLoadoutOverwrite != null) {
                                                    onAct(HeadlessCockpitAct.dismiss_loadout_overwrite) {}
                                                }
                                            }
                                        },
                                        onSaveLoadoutScopeChange = { next ->
                                            if (next != saveLoadoutScope) {
                                                saveLoadoutScope = next
                                                if (confirm is CockpitConfirm.OverwriteLoadout) confirm = null
                                                if (view.vault.pendingLoadoutOverwrite != null) {
                                                    onAct(HeadlessCockpitAct.dismiss_loadout_overwrite) {}
                                                }
                                            }
                                        },
                                        onSearchFieldFocus = { searchFieldFocused = it },
                                        onSaveNameFocus = { saveNameFocused = it },
                                        onPickReward = { questId, rewardId -> questRewards[questId] = rewardId },
                                        onAskConfirm = { confirm = it },
                                        onDismissConfirm = { confirm = null },
                                        onAct = { action -> onAct(action) {} },
                                        onOpenPage = onOpenPage,
                                    )
                                }
                            }
                        }
                        val tabs = @Composable {
                            CockpitTabs(
                                view = view,
                                selected = CockpitTab.of(pane, vaultTab),
                                onSelect = { tab ->
                                    if (tab.vault != null && tab.vault != vaultTab) onSelectVaultTab(tab.vault)
                                    if (tab.pane != normalizeAndroidPane(pane)) onSelectPane(tab.pane)
                                },
                            )
                        }
                        if (beside) {
                            Row(Modifier.fillMaxSize()) {
                                StatusColumn(
                                    view = view,
                                    vitals = vitals,
                                    confirm = confirm,
                                    confirmReady = confirmReady,
                                    clientError = clientError,
                                    onAskConfirm = { confirm = it },
                                    onDismissConfirm = { confirm = null },
                                    onAct = { action -> onAct(action) {} },
                                    onOpenPage = onOpenPage,
                                    onJumpToLog = { onSelectPane(CockpitPane.LOG) },
                                    modifier = Modifier
                                        .width(statusWidth)
                                        .fillMaxHeight(),
                                )
                                Column(
                                    modifier = Modifier
                                        .weight(1f)
                                        .fillMaxHeight()
                                        .padding(top = 8.dp),
                                ) {
                                    if (!headerCollapsed) tabs()
                                    content(
                                        Modifier
                                            .fillMaxWidth()
                                            .weight(1f),
                                    )
                                }
                            }
                        } else {
                            Column(
                                modifier = Modifier
                                    .fillMaxSize()
                                    .padding(top = 8.dp),
                            ) {
                                if (!headerCollapsed) {
                                    PinnedHeader(
                                        view = view,
                                        vitals = vitals,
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
                                    Spacer(Modifier.height(8.dp))
                                    tabs()
                                }
                                content(
                                    Modifier
                                        .fillMaxWidth()
                                        .weight(1f),
                                )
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
// Mode 2: In-Game Status (a column beside the content, or a header above it) + the Tabs
// -----------------------------------------------------------------------------------------------

@Composable
private fun PinnedHeader(
    view: HeadlessCockpitView,
    vitals: CockpitVitals,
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
            .padding(horizontal = 10.dp)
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

                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    RunButtons(
                        view = view,
                        onAct = onAct,
                        onAskStop = { onAskConfirm(CockpitConfirm.StopScript(SystemClock.uptimeMillis())) },
                        onOpenSearch = { onOpenPage(Page.Search) },
                    )
                }
                RefreshButton(view.refreshing) { onAct(HeadlessCockpitAct.refresh) }
            }

            // Row 2: Compact HP, MP, and Target micro-bars.
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                HpBar(view.stage, vitals, Modifier.weight(1f))
                MpBar(vitals, Modifier.weight(0.9f))
                TargetBar(vitals, Modifier.weight(1.25f))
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
            val disabledScriptReason = runDisabledReason(view)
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

/** Why the run control on offer is off, unless [RunButtons] offers a script search in its place. */
private fun runDisabledReason(view: HeadlessCockpitView): String? {
    if (offersScriptSearch(view)) return null
    return listOfNotNull(
        view.script.forceStop,
        view.script.stop,
        view.script.pause,
        view.script.start,
    ).firstOrNull { !it.enabled && it.reason.isNotEmpty() }?.reason
}

/** With no script loaded there is nothing to start: the way on is to pick one, as on the rail. */
private fun offersScriptSearch(view: HeadlessCockpitView): Boolean {
    val script = view.script
    return script.forceStop == null && script.stop == null &&
        (script.start == null || (script.name == null && !script.start.enabled))
}

/** The script's run controls, each taking [modifier] (a share of the status column's foot). */
@Composable
private fun RunButtons(
    view: HeadlessCockpitView,
    onAct: (HeadlessCockpitAct) -> Unit,
    onAskStop: () -> Unit,
    onOpenSearch: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val button = modifier.heightIn(min = 48.dp)
    val padding = PaddingValues(horizontal = 12.dp)
    val danger = ButtonDefaults.buttonColors(
        containerColor = Turu.Danger,
        contentColor = MaterialTheme.colorScheme.onError,
    )
    val forceStop = view.script.forceStop
    val stop = view.script.stop
    val pause = view.script.pause
    val start = view.script.start
    when {
        offersScriptSearch(view) -> FilledTonalButton(
            onClick = onOpenSearch,
            contentPadding = padding,
            modifier = button,
        ) { Text("Search scripts…", maxLines = 1) }
        forceStop != null -> Button(
            onClick = { onAct(HeadlessCockpitAct.script_stop) },
            enabled = forceStop.enabled,
            colors = danger,
            contentPadding = padding,
            modifier = button,
        ) { Text("Force stop", maxLines = 1) }
        stop != null -> {
            if (pause != null) {
                if (view.script.paused) {
                    Button(
                        onClick = { onAct(HeadlessCockpitAct.script_resume) },
                        enabled = pause.enabled,
                        contentPadding = padding,
                        modifier = button,
                    ) { Text("Resume", maxLines = 1) }
                } else {
                    FilledTonalButton(
                        onClick = { onAct(HeadlessCockpitAct.script_pause) },
                        enabled = pause.enabled,
                        contentPadding = padding,
                        modifier = button,
                    ) { Text("Pause", maxLines = 1) }
                }
            }
            Button(
                onClick = onAskStop,
                enabled = stop.enabled,
                colors = danger,
                contentPadding = padding,
                modifier = button,
            ) { Text("Stop", maxLines = 1) }
        }
        start != null -> Button(
            onClick = { onAct(HeadlessCockpitAct.script_start) },
            enabled = start.enabled,
            contentPadding = padding,
            modifier = button,
        ) { Text("Start", maxLines = 1) }
    }
}

@Composable
private fun RefreshButton(refreshing: Boolean, onClick: () -> Unit) {
    IconButton(onClick = onClick, enabled = !refreshing, modifier = Modifier.size(48.dp)) {
        if (refreshing) {
            CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = Turu.Accent)
        } else {
            Icon(Icons.Rounded.Refresh, contentDescription = "Refresh cockpit", tint = Turu.Muted)
        }
    }
}

/**
 * Who, how and where, down the content's side: it keeps still while the tabs change, and while a
 * field is typed in. What needs the user comes first and the rest scrolls under it; the run
 * controls hold the foot, where Stop's and Log out's questions take their place.
 */
@Composable
private fun StatusColumn(
    view: HeadlessCockpitView,
    vitals: CockpitVitals,
    confirm: CockpitConfirm?,
    confirmReady: Boolean,
    clientError: String?,
    onAskConfirm: (CockpitConfirm) -> Unit,
    onDismissConfirm: () -> Unit,
    onAct: (HeadlessCockpitAct) -> Unit,
    onOpenPage: (Page) -> Unit,
    onJumpToLog: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val scroll = rememberScrollState()
    val outcome = view.outcome?.takeIf {
        it.area == CockpitOutcomeArea.SESSION || it.area == CockpitOutcomeArea.SCRIPT
    }
    // News lands at the top: bring it back into view.
    LaunchedEffect(outcome, clientError, view.waits, view.errorBanner) {
        if (outcome != null || clientError != null || view.waits != null || view.errorBanner != null) {
            scroll.animateScrollTo(0)
        }
    }
    Column(
        modifier
            .background(Turu.Card)
            .drawBehind {
                drawLine(Turu.Edge, Offset(size.width - 1f, 0f), Offset(size.width - 1f, size.height), strokeWidth = 1f)
            },
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 12.dp, top = 6.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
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
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    BackendPill(view.backendShort)
                }
                Row(
                    modifier = Modifier.padding(top = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    StatusDot(view.statusTint.color(), Modifier.align(Alignment.Top).padding(top = 4.dp))
                    Text(
                        text = view.statusText,
                        style = MaterialTheme.typography.bodySmall,
                        color = view.statusTint.color(),
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            RefreshButton(view.refreshing) { onAct(HeadlessCockpitAct.refresh) }
        }

        Column(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .verticalScroll(scroll)
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            view.waits?.let { waits ->
                NoticeCard(
                    tint = Turu.Warning,
                    text = "Waiting for you: $waits",
                    actionLabel = "Open options".takeIf { waits == "Script Options" },
                    onAction = { onOpenPage(Page.ScriptOptions) },
                )
            }
            view.errorBanner?.let { err ->
                NoticeCard(tint = Turu.Danger, text = err, actionLabel = "View log", onAction = onJumpToLog)
            }
            outcome?.let { OutcomeLine(it) }
            clientError?.let { err ->
                Text(err, style = MaterialTheme.typography.bodySmall, color = Turu.Danger)
            }

            HpBar(view.stage, vitals)
            MpBar(vitals)
            TargetBar(vitals)

            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                val location = formatLocation(vitals)
                if (location.isNotEmpty()) {
                    Text(location, style = MaterialTheme.typography.bodySmall, color = Turu.Text)
                }
                val economy = formatClassAndEconomy(vitals, view.streamer)
                if (economy.isNotEmpty()) {
                    Text(economy, style = MaterialTheme.typography.bodySmall.tabular(), color = Turu.Muted)
                }
            }
        }

        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            when (confirm) {
                is CockpitConfirm.StopScript -> FootConfirm(
                    text = view.script.name?.let { "Stop \"$it\"?" } ?: "Stop the running script?",
                    confirmLabel = "Stop",
                    confirmEnabled = confirmReady,
                    onConfirm = {
                        onDismissConfirm()
                        onAct(HeadlessCockpitAct.script_stop)
                    },
                    onCancel = onDismissConfirm,
                )
                is CockpitConfirm.LogOut -> FootConfirm(
                    text = "Log out of this session? Any running script will stop.",
                    confirmLabel = "Log out",
                    confirmEnabled = confirmReady,
                    onConfirm = {
                        onDismissConfirm()
                        onAct(HeadlessCockpitAct.log_out)
                    },
                    onCancel = onDismissConfirm,
                )
                else -> {
                    runDisabledReason(view)?.let { reason ->
                        Text(
                            text = reason,
                            style = MaterialTheme.typography.bodySmall,
                            color = Turu.Muted,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        RunButtons(
                            view = view,
                            onAct = onAct,
                            onAskStop = { onAskConfirm(CockpitConfirm.StopScript(SystemClock.uptimeMillis())) },
                            onOpenSearch = { onOpenPage(Page.Search) },
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }
        }
    }
}

/** A question in the run controls' place, Cancel where Stop was: a second tap there undoes the first. */
@Composable
private fun FootConfirm(
    text: String,
    confirmLabel: String,
    confirmEnabled: Boolean,
    onConfirm: () -> Unit,
    onCancel: () -> Unit,
) {
    // Over the keyboard the column is too short for the question and full-height buttons.
    val focus = LocalFocusManager.current
    LaunchedEffect(Unit) { focus.clearFocus() }
    Text(text, style = MaterialTheme.typography.bodySmall, color = Turu.Text, maxLines = 3, overflow = TextOverflow.Ellipsis)
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Button(
            onClick = onConfirm,
            enabled = confirmEnabled,
            colors = ButtonDefaults.buttonColors(
                containerColor = Turu.Danger,
                contentColor = MaterialTheme.colorScheme.onError,
            ),
            contentPadding = PaddingValues(horizontal = 12.dp),
            modifier = Modifier
                .weight(1f)
                .heightIn(min = 48.dp),
        ) { Text(confirmLabel, maxLines = 1) }
        OutlinedButton(
            onClick = onCancel,
            contentPadding = PaddingValues(horizontal = 12.dp),
            modifier = Modifier
                .weight(1f)
                .heightIn(min = 48.dp),
        ) { Text("Cancel", maxLines = 1) }
    }
}

/** [InlineBanner] for the status column: too narrow for a button beside the words, so all of it is one. */
@Composable
private fun NoticeCard(tint: Color, text: String, actionLabel: String?, onAction: () -> Unit) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(MaterialTheme.shapes.small)
            .background(tint.copy(alpha = 0.14f))
            .border(1.dp, tint.copy(alpha = 0.5f), MaterialTheme.shapes.small)
            .then(if (actionLabel != null) Modifier.clickable(role = Role.Button, onClick = onAction) else Modifier)
            .heightIn(min = 48.dp)
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.bodySmall,
            color = Turu.Text,
            maxLines = 4,
            overflow = TextOverflow.Ellipsis,
        )
        if (actionLabel != null) Text(actionLabel, style = MaterialTheme.typography.labelMedium, color = tint)
    }
}

@Composable
private fun HpBar(stage: CockpitStage, vitals: CockpitVitals, modifier: Modifier = Modifier) {
    val dead = stage == CockpitStage.DEAD || (vitals.hpMax > 0L && vitals.hp <= 0L)
    VitalMicroBar(
        label = "HP",
        valueText = if (dead) "Dead" else formatHpPair(vitals.hp, vitals.hpMax),
        fraction = if (dead) 0f else barFraction(vitals.hp, vitals.hpMax),
        fillColor = hpBarColor(stage, vitals.hp, vitals.hpMax),
        valueColor = if (dead) Turu.Danger else Turu.Text,
        modifier = modifier,
    )
}

@Composable
private fun MpBar(vitals: CockpitVitals, modifier: Modifier = Modifier) {
    VitalMicroBar(
        label = "MP",
        valueText = formatHpPair(vitals.mp, vitals.mpMax),
        fraction = barFraction(vitals.mp, vitals.mpMax),
        fillColor = Turu.Blue,
        valueColor = Turu.Text,
        modifier = modifier,
    )
}

@Composable
private fun TargetBar(vitals: CockpitVitals, modifier: Modifier = Modifier) {
    val target = vitals.target
    VitalMicroBar(
        label = target?.name ?: "Target",
        valueText = target?.let { formatHpPair(it.hp, it.hpMax) } ?: "None",
        fraction = target?.let { barFraction(it.hp, it.hpMax) } ?: 0f,
        fillColor = Turu.Danger,
        valueColor = if (target != null) Turu.Text else Turu.Muted,
        modifier = modifier,
    )
}

@Composable
private fun CockpitTabs(
    view: HeadlessCockpitView,
    selected: CockpitTab,
    onSelect: (CockpitTab) -> Unit,
) {
    val unread = view.chat.unread.toInt()
    val pending = view.vault.drops.size + view.vault.quests.count { it.completable }
    ConnectedChoice(
        options = CockpitTab.entries,
        selected = selected,
        onPick = onSelect,
        scroll = true,
        modifier = Modifier.padding(start = 10.dp, end = 10.dp, bottom = 8.dp),
        description = { tab ->
            when (tab) {
                CockpitTab.CHAT -> if (unread > 0) "Chat, $unread unread" else "Chat"
                CockpitTab.DROPS -> if (pending > 0) "Drops and Quests, $pending pending" else "Drops and Quests"
                CockpitTab.OPTIONS -> "Options and Loadouts"
                else -> tab.label
            }
        },
    ) { tab ->
        val count = when (tab) {
            CockpitTab.CHAT -> unread
            CockpitTab.DROPS -> pending
            else -> 0
        }
        Text(
            text = if (count > 0) "${tab.label} ($count)" else tab.label,
            style = MaterialTheme.typography.labelMedium.tabular(),
            maxLines = 1,
            softWrap = false,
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
            .padding(start = 10.dp, end = 10.dp, top = 2.dp, bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (!moveTyping) {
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
                    style = MaterialTheme.typography.bodyMedium.tabular(),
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
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(MaterialTheme.shapes.medium)
                    .background(Turu.Card)
                    .padding(horizontal = 12.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Metric("Kills", formatCompactNumber(t.kills.toLong()), Modifier.weight(1f))
                    Metric("Drops", formatCompactNumber(t.drops.toLong()), Modifier.weight(1f))
                    Metric("Quests", "${t.questsCompleted}/${t.questsAccepted}", Modifier.weight(1f))
                    Metric("Deaths", formatCompactNumber(t.deaths.toLong()), Modifier.weight(1f))
                    Metric("Relogins", formatCompactNumber(t.relogins.toLong()), Modifier.weight(1f))
                }
                val rates = listOfNotNull(
                    t.killsPerHour?.let { "$it kills" },
                    t.goldPerHour?.let { "$it gold" },
                    t.xpPerHour?.let { "$it XP" },
                )
                val note = if (rates.isNotEmpty()) rates.joinToString(" · ") else view.script.lastRunText
                note?.let { Text(it, style = MaterialTheme.typography.bodySmall.tabular(), color = Turu.Muted) }
            }
        }

        // Quick Move (kept at the same composition slot while typing so focus is never dropped).
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OutlinedTextField(
                value = moveMap,
                onValueChange = onMoveMapChange,
                label = { Text("Map or map-room", maxLines = 1, overflow = TextOverflow.Ellipsis) },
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
                modifier = Modifier
                    .padding(top = FIELD_LABEL_INSET)
                    .heightIn(min = 48.dp),
            ) { Text("Join") }
            if (!moveTyping && !compactMoveRow) {
                OutlinedButton(
                    onClick = { onAct(HeadlessCockpitAct.go_home) },
                    modifier = Modifier
                    .padding(top = FIELD_LABEL_INSET)
                    .heightIn(min = 48.dp),
                ) { Text("House") }
                OutlinedButton(
                    onClick = { onAct(HeadlessCockpitAct.rest) },
                    modifier = Modifier
                    .padding(top = FIELD_LABEL_INSET)
                    .heightIn(min = 48.dp),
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
                    modifier = Modifier
                    .padding(top = FIELD_LABEL_INSET)
                    .heightIn(min = 48.dp),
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

        if (!moveTyping) {
            HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f))
            SessionActions(view = view, onAct = onAct, onAskLogOut = onAskLogOut, onOpenPage = onOpenPage)
        }
    }
}

/** The script's pages and the game on one line, the connection on the next. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SessionActions(
    view: HeadlessCockpitView,
    onAct: (HeadlessCockpitAct) -> Unit,
    onAskLogOut: () -> Unit,
    onOpenPage: (Page) -> Unit,
) {
    val button = Modifier.heightIn(min = 48.dp)
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedButton(onClick = { onOpenPage(Page.Search) }, contentPadding = PaddingValues(horizontal = 16.dp), modifier = button) { Text("Change script…") }
            OutlinedButton(onClick = { onOpenPage(Page.Scripts) }, contentPadding = PaddingValues(horizontal = 16.dp), modifier = button) { Text("Scripts") }
            OutlinedButton(onClick = { onOpenPage(Page.Stats) }, contentPadding = PaddingValues(horizontal = 16.dp), modifier = button) { Text("Stats…") }
            if (view.canShowGame) {
                OutlinedButton(onClick = { onAct(HeadlessCockpitAct.show_game) }, contentPadding = PaddingValues(horizontal = 16.dp), modifier = button) { Text("Show game") }
            }
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (view.canRelog) {
                FilledTonalButton(
                    onClick = { onAct(HeadlessCockpitAct.relogin) },
                    enabled = !view.loggingIn,
                    contentPadding = PaddingValues(horizontal = 16.dp),
                    modifier = button,
                ) {
                    Text(
                        text = if (view.reloginServer.isNotEmpty()) "Relogin (${view.reloginServer})" else "Relogin",
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (view.canLogOut) {
                OutlinedButton(onClick = onAskLogOut, contentPadding = PaddingValues(horizontal = 16.dp), modifier = button) { Text("Log out") }
            }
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
    skillsInOneRow: Boolean,
    vitals: CockpitVitals,
    onAct: (HeadlessCockpitAct) -> Unit,
) {
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(start = 10.dp, end = 10.dp, top = 2.dp, bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item(key = "combat_actions") {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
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
                            contentPadding = PaddingValues(horizontal = 16.dp),
                        modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text("Stop Auto") }
                    } else {
                        FilledTonalButton(
                            onClick = { onAct(HeadlessCockpitAct.auto_attack) },
                            enabled = view.auto.start.enabled,
                            contentPadding = PaddingValues(horizontal = 16.dp),
                        modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text("Auto Attack") }
                        FilledTonalButton(
                            onClick = { onAct(HeadlessCockpitAct.auto_hunt) },
                            enabled = view.auto.start.enabled,
                            contentPadding = PaddingValues(horizontal = 16.dp),
                        modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text("Auto Hunt") }
                    }
                    Button(
                        onClick = { onAct(HeadlessCockpitAct.attack_any) },
                        contentPadding = PaddingValues(horizontal = 16.dp),
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Attack") }
                    OutlinedButton(
                        onClick = { onAct(HeadlessCockpitAct.cancel_target) },
                        enabled = vitals.target != null,
                        contentPadding = PaddingValues(horizontal = 16.dp),
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Cancel") }
                    OutlinedButton(
                        onClick = { onAct(HeadlessCockpitAct.leave_combat) },
                        enabled = vitals.inCombat,
                        contentPadding = PaddingValues(horizontal = 16.dp),
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Leave") }
                }
                if (!view.auto.running && !view.auto.start.enabled && view.auto.start.reason.isNotEmpty()) {
                    Text(view.auto.start.reason, style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
                }
            }
        }

        item(key = "skill_bar") {
            SkillBar(
                skills = view.combat.skills,
                oneRow = skillsInOneRow,
                onCast = { slot -> onAct(HeadlessCockpitAct.use_skill(slot)) },
            )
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
                StatePill(
                    text = if (vitals.inCombat) "In combat" else "Idle",
                    color = if (vitals.inCombat) Turu.Warning else Turu.Muted,
                )
                if (view.auto.running) {
                    view.auto.mode?.let { mode -> StatePill(mode, Turu.Success) }
                }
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

/** The five skills in a row, or with less room three and two, each on one line. */
@Composable
private fun SkillBar(skills: List<CockpitSkill>, oneRow: Boolean, onCast: (Long) -> Unit) {
    val perRow = if (oneRow) 5 else 3
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        for (slots in (1L..5L).chunked(perRow)) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(IntrinsicSize.Max),
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                for (slot in slots) {
                    SkillTile(
                        slot = slot,
                        skill = skills.firstOrNull { it.slot == slot },
                        stacked = oneRow,
                        onCast = { onCast(slot) },
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxHeight(),
                    )
                }
                if (slots.size < perRow) Spacer(Modifier.weight((perRow - slots.size).toFloat()))
            }
        }
    }
}

/** One skill: its slot and mana over its name ([stacked]), or all on one line. */
@Composable
private fun SkillTile(
    slot: Long,
    skill: CockpitSkill?,
    stacked: Boolean,
    onCast: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val empty = skill == null || skill.empty
    val usable = skill?.usable == true && !empty
    val name = skill?.name?.takeIf { !empty && it.isNotEmpty() } ?: "Empty"
    val mana = skill?.mana ?: 0L
    val desc = if (empty) "Skill slot $slot, empty" else "Skill $slot, $name, $mana mana"
    val number = @Composable {
        Text(
            text = "$slot",
            style = MaterialTheme.typography.labelSmall.tabular(),
            color = if (usable) Turu.Accent else Turu.Muted,
        )
    }
    val cost = @Composable {
        if (!empty && mana > 0L) {
            Text("${mana}m", style = MaterialTheme.typography.labelSmall.tabular(), color = Turu.Blue)
        }
    }
    val title = @Composable { lines: Int, title: Modifier ->
        Text(
            text = name,
            style = MaterialTheme.typography.labelMedium,
            color = if (usable) Turu.Text else Turu.Muted,
            maxLines = lines,
            overflow = TextOverflow.Ellipsis,
            modifier = title,
        )
    }
    val tile = modifier
        .heightIn(min = 48.dp)
        .clip(MaterialTheme.shapes.small)
        .background(if (empty) Turu.Panel else Turu.Card)
        .border(1.dp, if (usable) Turu.Edge else Turu.Edge.copy(alpha = 0.45f), MaterialTheme.shapes.small)
        .clickable(enabled = !empty, role = Role.Button, onClick = onCast)
        .clearAndSetSemantics { contentDescription = desc }
        .padding(horizontal = 6.dp, vertical = 6.dp)
    if (stacked) {
        Column(tile, verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                number()
                cost()
            }
            title(2, Modifier)
        }
    } else {
        Row(tile, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            number()
            title(2, Modifier.weight(1f))
            cost()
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
            .background(if (monster.targeted) Turu.AccentTint else Turu.Card)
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
            style = MaterialTheme.typography.labelMedium.tabular(),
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
            .padding(start = 10.dp, end = 10.dp, bottom = 8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "Script log",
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
            .padding(start = 10.dp, end = 10.dp, bottom = 8.dp),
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
// The model's Vault pane: the Drops, Bag, Bank and Options tabs
// -----------------------------------------------------------------------------------------------

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun VaultAndOptionsPane(
    view: HeadlessCockpitView,
    vaultTab: CockpitVaultTab,
    wideRows: Boolean,
    searching: Boolean,
    bagSearch: String,
    bagCategory: AndroidVaultCategory,
    bankSearch: String,
    bankCategory: AndroidVaultCategory,
    saveLoadoutOpen: Boolean,
    saveLoadoutName: String,
    saveLoadoutScope: CockpitLoadoutScope,
    serverOverwriteReady: Boolean,
    inlineError: String?,
    questRewards: Map<Long, Long>,
    confirm: CockpitConfirm?,
    confirmReady: Boolean,
    onBagSearchChange: (String) -> Unit,
    onBagCategoryChange: (AndroidVaultCategory) -> Unit,
    onBankSearchChange: (String) -> Unit,
    onBankCategoryChange: (AndroidVaultCategory) -> Unit,
    onToggleSaveLoadout: () -> Unit,
    onCloseSaveLoadout: () -> Unit,
    onSaveLoadoutNameChange: (String) -> Unit,
    onSaveLoadoutScopeChange: (CockpitLoadoutScope) -> Unit,
    onSearchFieldFocus: (Boolean) -> Unit,
    onSaveNameFocus: (Boolean) -> Unit,
    onPickReward: (Long, Long) -> Unit,
    onAskConfirm: (CockpitConfirm) -> Unit,
    onDismissConfirm: () -> Unit,
    onAct: (HeadlessCockpitAct) -> Unit,
    onOpenPage: (Page) -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(horizontal = 10.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (inlineError != null) {
            Text(
                text = inlineError,
                style = MaterialTheme.typography.bodySmall,
                color = Turu.Danger,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }

        when (vaultTab) {
            CockpitVaultTab.DROPSQUESTS -> DropsAndQuestsSubPane(
                view = view,
                wideRows = wideRows,
                questRewards = questRewards,
                onPickReward = onPickReward,
                onAct = onAct,
                onOpenPage = onOpenPage,
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f),
            )
            CockpitVaultTab.BAG -> VaultContainerSubPane(
                container = CockpitVaultContainer.BAG,
                view = view,
                wideRows = wideRows,
                searching = searching,
                search = bagSearch,
                category = bagCategory,
                saveLoadoutOpen = saveLoadoutOpen,
                saveLoadoutName = saveLoadoutName,
                saveLoadoutScope = saveLoadoutScope,
                serverOverwriteReady = serverOverwriteReady,
                confirm = confirm,
                confirmReady = confirmReady,
                onSearchChange = onBagSearchChange,
                onCategoryChange = onBagCategoryChange,
                onToggleSaveLoadout = onToggleSaveLoadout,
                onCloseSaveLoadout = onCloseSaveLoadout,
                onSaveLoadoutNameChange = onSaveLoadoutNameChange,
                onSaveLoadoutScopeChange = onSaveLoadoutScopeChange,
                onSearchFieldFocus = onSearchFieldFocus,
                onSaveNameFocus = onSaveNameFocus,
                onAskConfirm = onAskConfirm,
                onDismissConfirm = onDismissConfirm,
                onAct = onAct,
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f),
            )
            CockpitVaultTab.BANK -> VaultContainerSubPane(
                container = CockpitVaultContainer.BANK,
                view = view,
                wideRows = wideRows,
                searching = searching,
                search = bankSearch,
                category = bankCategory,
                saveLoadoutOpen = false,
                saveLoadoutName = "",
                saveLoadoutScope = CockpitLoadoutScope.ACCOUNT,
                serverOverwriteReady = false,
                confirm = confirm,
                confirmReady = confirmReady,
                onSearchChange = onBankSearchChange,
                onCategoryChange = onBankCategoryChange,
                onToggleSaveLoadout = {},
                onCloseSaveLoadout = {},
                onSaveLoadoutNameChange = {},
                onSaveLoadoutScopeChange = {},
                onSearchFieldFocus = onSearchFieldFocus,
                onSaveNameFocus = {},
                onAskConfirm = onAskConfirm,
                onDismissConfirm = onDismissConfirm,
                onAct = onAct,
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f),
            )
            CockpitVaultTab.OPTIONS -> OptionsAndLoadoutsSubPane(
                view = view,
                wideRows = wideRows,
                saveLoadoutOpen = saveLoadoutOpen,
                saveLoadoutName = saveLoadoutName,
                saveLoadoutScope = saveLoadoutScope,
                serverOverwriteReady = serverOverwriteReady,
                confirm = confirm,
                confirmReady = confirmReady,
                onToggleSaveLoadout = onToggleSaveLoadout,
                onCloseSaveLoadout = onCloseSaveLoadout,
                onSaveLoadoutNameChange = onSaveLoadoutNameChange,
                onSaveLoadoutScopeChange = onSaveLoadoutScopeChange,
                onSaveNameFocus = onSaveNameFocus,
                onAskConfirm = onAskConfirm,
                onDismissConfirm = onDismissConfirm,
                onAct = onAct,
                onOpenPage = onOpenPage,
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f),
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DropsAndQuestsSubPane(
    view: HeadlessCockpitView,
    wideRows: Boolean,
    questRewards: Map<Long, Long>,
    onPickReward: (Long, Long) -> Unit,
    onAct: (HeadlessCockpitAct) -> Unit,
    onOpenPage: (Page) -> Unit,
    modifier: Modifier = Modifier,
) {
    LazyColumn(
        modifier = modifier,
        contentPadding = PaddingValues(top = 2.dp, bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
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
                        Text("Pending drops", style = MaterialTheme.typography.titleSmall, color = Turu.Text)
                        CountChip(view.vault.drops.size)
                    }
                    Button(
                        onClick = { onAct(HeadlessCockpitAct.pickup_all_drops) },
                        enabled = hasDrops,
                        contentPadding = PaddingValues(horizontal = 16.dp),
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Pick up all") }
                    OutlinedButton(
                        onClick = { onAct(HeadlessCockpitAct.reject_all_drops) },
                        enabled = hasDrops,
                        contentPadding = PaddingValues(horizontal = 16.dp),
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Reject all") }
                    OutlinedButton(
                        onClick = { onOpenPage(Page.CurrentDrops) },
                        contentPadding = PaddingValues(horizontal = 16.dp),
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("All drops…") }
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
                        .background(Turu.Card)
                        .border(1.dp, Turu.Edge.copy(alpha = 0.5f), MaterialTheme.shapes.small)
                        .padding(start = 10.dp, end = 6.dp, top = 4.dp, bottom = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (drop.coins) StatePill("AC", Turu.Warning)
                    if (drop.refused) StatePill("Refused", Turu.Muted)
                    val title = if (drop.quantity > 1L) "${drop.name} x${drop.quantity}" else drop.name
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

        item(key = "quests_header") {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text("Active quests", style = MaterialTheme.typography.titleSmall, color = Turu.Text)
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
                    wide = wideRows,
                    selectedRewardId = questRewards[quest.id],
                    onPickReward = { rewardId -> onPickReward(quest.id, rewardId) },
                    onTurnIn = { rewardId ->
                        onAct(HeadlessCockpitAct.complete_quest(CockpitQuestCompleteReq(quest.id, rewardId)))
                    },
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun VaultContainerSubPane(
    container: CockpitVaultContainer,
    view: HeadlessCockpitView,
    wideRows: Boolean,
    /** The keyboard is up for the search: the list gives its height to what it finds. */
    searching: Boolean,
    search: String,
    category: AndroidVaultCategory,
    saveLoadoutOpen: Boolean,
    saveLoadoutName: String,
    saveLoadoutScope: CockpitLoadoutScope,
    serverOverwriteReady: Boolean,
    confirm: CockpitConfirm?,
    confirmReady: Boolean,
    onSearchChange: (String) -> Unit,
    onCategoryChange: (AndroidVaultCategory) -> Unit,
    onToggleSaveLoadout: () -> Unit,
    onCloseSaveLoadout: () -> Unit,
    onSaveLoadoutNameChange: (String) -> Unit,
    onSaveLoadoutScopeChange: (CockpitLoadoutScope) -> Unit,
    onSearchFieldFocus: (Boolean) -> Unit,
    onSaveNameFocus: (Boolean) -> Unit,
    onAskConfirm: (CockpitConfirm) -> Unit,
    onDismissConfirm: () -> Unit,
    onAct: (HeadlessCockpitAct) -> Unit,
    modifier: Modifier = Modifier,
) {
    val isBag = container == CockpitVaultContainer.BAG
    val items = if (isBag) view.vault.bagItems else view.vault.bankItems
    val total = (if (isBag) view.vault.bagTotal else view.vault.bankTotal).toInt()
    val serverSearch = if (isBag) view.vault.bagSearch else view.vault.bankSearch
    val serverFallback = total > items.size || serverSearch.isNotEmpty()
    val categories = when {
        isBag -> AndroidVaultCategory.BAG
        view.vault.bankLoaded -> AndroidVaultCategory.BANK
        else -> AndroidVaultCategory.BANK_PREVIEW
    }
    val filtered = remember(items, category, search) {
        items.filter { category.matches(it) && vaultItemMatchesSearch(it, search) }
    }
    val scriptRunning = view.options.scriptRunningName
    val askLoadBank = {
        if (scriptRunning != null) {
            onAskConfirm(CockpitConfirm.LoadBank(SystemClock.uptimeMillis()))
        } else {
            onAct(HeadlessCockpitAct.load_bank(stop = false))
        }
    }

    val readyToList = if (isBag) {
        view.vault.bagLoaded || view.vault.bagItems.isNotEmpty() || view.vault.bagSearch.isNotEmpty()
    } else {
        view.vault.bankLoaded || view.vault.bankItems.isNotEmpty() || view.vault.bankSearch.isNotEmpty()
    }

    LazyColumn(
        modifier = modifier,
        contentPadding = PaddingValues(top = 2.dp, bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        // Search and its actions, then what they answered.
        item(key = "vault_util_${container.name}") {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                val triggerSearch = {
                    if (serverFallback) {
                        onAct(HeadlessCockpitAct.set_vault_search(CockpitVaultSearchReq(container, search.trim())))
                    }
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (readyToList) {
                        OutlinedTextField(
                            value = search,
                            onValueChange = onSearchChange,
                            placeholder = {
                                Text("Search name, ID, or enhancement", maxLines = 1, overflow = TextOverflow.Ellipsis)
                            },
                            singleLine = true,
                            shape = MaterialTheme.shapes.medium,
                            colors = fieldColors(),
                            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search, autoCorrectEnabled = false),
                            keyboardActions = KeyboardActions(onSearch = { triggerSearch() }),
                            modifier = Modifier
                                .weight(1f)
                                .onFocusChanged { onSearchFieldFocus(it.isFocused) },
                        )
                    } else {
                        Spacer(Modifier.weight(1f))
                    }
                    if (serverFallback) {
                        FilledTonalButton(
                            onClick = triggerSearch,
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text("Search") }
                    }
                    if (search.isNotEmpty() || serverSearch.isNotEmpty()) {
                        OutlinedButton(
                            onClick = {
                                onSearchChange("")
                                if (serverSearch.isNotEmpty()) {
                                    onAct(HeadlessCockpitAct.set_vault_search(CockpitVaultSearchReq(container, "")))
                                }
                            },
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text("Clear") }
                    }
                    if (isBag || view.vault.bankLoaded) {
                        val loading = if (isBag) view.vault.bagLoading else view.vault.bankLoading
                        IconButton(
                            onClick = { onAct(HeadlessCockpitAct.refresh_vault(container)) },
                            enabled = !loading,
                            modifier = Modifier.size(48.dp),
                        ) {
                            if (loading) {
                                CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = Turu.Accent)
                            } else {
                                Icon(
                                    Icons.Rounded.Refresh,
                                    contentDescription = if (isBag) "Read the bag again" else "Read the bank again",
                                    tint = Turu.Muted,
                                )
                            }
                        }
                    }
                    VaultMenu(
                        isBag = isBag,
                        bankLoaded = view.vault.bankLoaded,
                        saveLoadoutOpen = saveLoadoutOpen,
                        busy = view.vault.busy,
                        bankLoading = view.vault.bankLoading,
                        onToggleSaveLoadout = onToggleSaveLoadout,
                        onLoadBank = askLoadBank,
                        onDepositAcMisc = {
                            if (scriptRunning != null) {
                                onAskConfirm(CockpitConfirm.DepositAcMisc(SystemClock.uptimeMillis()))
                            } else {
                                onAct(HeadlessCockpitAct.deposit_ac_misc(stop = false))
                            }
                        },
                    )
                }

                if (!isBag && confirm is CockpitConfirm.LoadBank) {
                    val running = scriptRunning ?: "the running script"
                    InlineConfirmStrip(
                        tint = Turu.Danger,
                        text = "Stop $running and load the bank?",
                        confirmLabel = "Stop & load",
                        cancelLabel = "Cancel",
                        confirmEnabled = confirmReady,
                        onConfirm = {
                            onDismissConfirm()
                            onAct(HeadlessCockpitAct.load_bank(stop = true))
                        },
                        onCancel = onDismissConfirm,
                    )
                }

                if (confirm is CockpitConfirm.DepositAcMisc) {
                    val running = scriptRunning ?: "the running script"
                    InlineConfirmStrip(
                        tint = Turu.Danger,
                        text = "Stop $running and bank AC misc items?",
                        confirmLabel = "Stop & bank",
                        cancelLabel = "Cancel",
                        confirmEnabled = confirmReady,
                        onConfirm = {
                            onDismissConfirm()
                            onAct(HeadlessCockpitAct.deposit_ac_misc(stop = true))
                        },
                        onCancel = onDismissConfirm,
                    )
                }

                if (isBag && !searching && view.vault.bagSlots > 0L) {
                    Text(
                        text = "${view.vault.bagUsed}/${view.vault.bagSlots} bag slots used",
                        style = MaterialTheme.typography.bodySmall.tabular(),
                        color = Turu.Muted,
                    )
                }
                if (!isBag && !searching) {
                    val bankNote = when {
                        view.vault.bankLoaded -> {
                            val age = view.vault.bankAsOfText?.let { " · loaded $it" } ?: ""
                            if (view.vault.bankSlots > 0L) {
                                "${formatCompactNumber(view.vault.bankUsed)}/${formatCompactNumber(view.vault.bankSlots)} bank slots used$age"
                            } else {
                                "Bank loaded$age"
                            }
                        }
                        view.vault.bankItems.isNotEmpty() || view.vault.bankSearch.isNotEmpty() -> {
                            val age = view.vault.bankAsOfText?.let { " ($it)" } ?: ""
                            "Bank not loaded: showing ${view.vault.bankTotal} cached wearables$age. Tap Load bank to read everything."
                        }
                        else -> "Bank not loaded. Tap Load bank to open and read your bank on demand."
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = bankNote,
                            style = MaterialTheme.typography.bodySmall,
                            color = Turu.Muted,
                            modifier = Modifier.weight(1f),
                        )
                        if (!view.vault.bankLoaded) {
                            Button(
                                onClick = askLoadBank,
                                enabled = !view.vault.busy && !view.vault.bankLoading,
                                modifier = Modifier.heightIn(min = 48.dp),
                            ) { Text(if (view.vault.bankLoading) "Loading bank…" else "Load bank") }
                        }
                    }
                }

                val areaMatch = if (isBag) {
                    view.outcome?.takeIf {
                        it.area == CockpitOutcomeArea.BAG || it.area == CockpitOutcomeArea.LOADOUTS
                    }
                } else {
                    view.outcome?.takeIf { it.area == CockpitOutcomeArea.BANK }
                }
                areaMatch?.let { OutcomeLine(it) }

                val err = if (isBag) view.vault.bagError else view.vault.bankError
                err?.let { msg ->
                    InlineBanner(
                        tint = Turu.Danger,
                        text = msg,
                        actionLabel = "Retry",
                        onAction = { onAct(HeadlessCockpitAct.refresh_vault(container)) },
                    )
                }
            }
        }

        if (isBag && (saveLoadoutOpen || view.vault.pendingLoadoutOverwrite != null)) {
            item(key = "vault_save_loadout") {
                SaveLoadoutCard(
                    view = view,
                    saveLoadoutOpen = saveLoadoutOpen,
                    name = saveLoadoutName,
                    scope = saveLoadoutScope,
                    serverOverwriteReady = serverOverwriteReady,
                    confirm = confirm,
                    confirmReady = confirmReady,
                    onNameChange = onSaveLoadoutNameChange,
                    onScopeChange = onSaveLoadoutScopeChange,
                    onFieldFocus = onSaveNameFocus,
                    onAskConfirm = onAskConfirm,
                    onDismissConfirm = onDismissConfirm,
                    onClose = onCloseSaveLoadout,
                    onAct = onAct,
                )
            }
        }

        // What is worn, where it is the subject: under its filter, and under the form that saves it.
        val showEquipped = category == AndroidVaultCategory.EQUIPPED || saveLoadoutOpen
        if (isBag && showEquipped && view.vault.equipped.isNotEmpty()) {
            item(key = "vault_equipped") {
                EquippedStrip(view.vault.equipped)
            }
        }

        if (!readyToList) {
            if (isBag) {
                item(key = "bag_unloaded") {
                    Text(
                        text = if (view.vault.bagLoading) "Reading bag…" else "Tap Refresh to load bag items.",
                        style = MaterialTheme.typography.bodySmall,
                        color = Turu.Muted,
                    )
                }
            }
            return@LazyColumn
        }

        // Category filter chips.
        item(key = "vault_search_${container.name}") {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (!searching) LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    items(categories, key = { it.name }) { cat ->
                        val selected = category == cat
                        FilterChip(
                            selected = selected,
                            onClick = { onCategoryChange(cat) },
                            label = { Text(cat.label, maxLines = 1) },
                            colors = FilterChipDefaults.filterChipColors(
                                selectedContainerColor = Turu.AccentTint,
                                selectedLabelColor = Turu.Text,
                            ),
                            modifier = Modifier.heightIn(min = 48.dp),
                        )
                    }
                }

                if (total > items.size) {
                    Text(
                        text = "Showing ${items.size} of $total items. Tap Search to query the full ${if (isBag) "bag" else "bank"}.",
                        style = MaterialTheme.typography.bodySmall,
                        color = Turu.Warning,
                    )
                } else if (serverSearch.isNotEmpty()) {
                    Text(
                        text = "$total matches for \"$serverSearch\"",
                        style = MaterialTheme.typography.bodySmall,
                        color = Turu.Muted,
                    )
                }
            }
        }

        if (filtered.isEmpty()) {
            item(key = "vault_empty_${container.name}") {
                val msg = when {
                    items.isEmpty() && serverSearch.isNotEmpty() -> "No items matched \"$serverSearch\"."
                    items.isEmpty() -> if (isBag) "Your bag is empty." else "Your bank is empty."
                    else -> "No items match the current search or category filter."
                }
                Text(msg, style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
            }
        } else {
            itemsIndexed(filtered, key = { i, item -> "vitem_${container.name}_${item.id}_$i" }) { _, item ->
                VaultItemCard(
                    container = container,
                    item = item,
                    wide = wideRows,
                    busy = view.vault.busy,
                    scriptRunningName = scriptRunning,
                    confirm = confirm,
                    confirmReady = confirmReady,
                    onAskConfirm = onAskConfirm,
                    onDismissConfirm = onDismissConfirm,
                    onAct = onAct,
                )
            }
        }
    }
}

/** The Bag's and Bank's rarer actions, behind their search row's ⋮. */
@Composable
private fun VaultMenu(
    isBag: Boolean,
    bankLoaded: Boolean,
    saveLoadoutOpen: Boolean,
    busy: Boolean,
    bankLoading: Boolean,
    onToggleSaveLoadout: () -> Unit,
    onLoadBank: () -> Unit,
    onDepositAcMisc: () -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { open = true }, modifier = Modifier.size(48.dp)) {
            Icon(
                Icons.Rounded.MoreVert,
                contentDescription = if (isBag) "Bag: save loadout, bank AC misc" else "Bank: reload, bank AC misc",
                tint = Turu.Muted,
            )
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }, containerColor = Turu.Card) {
            if (isBag) {
                DropdownMenuItem(
                    text = { Text(if (saveLoadoutOpen) "Close save loadout" else "Save loadout…") },
                    onClick = {
                        open = false
                        onToggleSaveLoadout()
                    },
                )
            } else if (bankLoaded) {
                DropdownMenuItem(
                    text = { Text(if (bankLoading) "Loading bank…" else "Reload bank") },
                    enabled = !busy && !bankLoading,
                    onClick = {
                        open = false
                        onLoadBank()
                    },
                )
            }
            DropdownMenuItem(
                text = { Text("Bank AC misc items") },
                enabled = !busy,
                onClick = {
                    open = false
                    onDepositAcMisc()
                },
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun EquippedStrip(equipped: List<CockpitEquippedSlot>) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(MaterialTheme.shapes.small)
            .background(Turu.Card)
            .border(1.dp, Turu.Edge.copy(alpha = 0.6f), MaterialTheme.shapes.small)
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text("Equipped", style = MaterialTheme.typography.labelSmall, color = Turu.Muted)
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            for (slot in equipped) {
                val label = if (slot.enhancementLabel.isNotEmpty()) {
                    "${slot.slot}: ${slot.name} · ${slot.enhancementLabel}"
                } else {
                    "${slot.slot}: ${slot.name}"
                }
                StatePill(label, if (slot.slot == "Class") Turu.Text else Turu.Muted)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SaveLoadoutCard(
    view: HeadlessCockpitView,
    saveLoadoutOpen: Boolean,
    name: String,
    scope: CockpitLoadoutScope,
    serverOverwriteReady: Boolean,
    confirm: CockpitConfirm?,
    confirmReady: Boolean,
    onNameChange: (String) -> Unit,
    onScopeChange: (CockpitLoadoutScope) -> Unit,
    onFieldFocus: (Boolean) -> Unit,
    onAskConfirm: (CockpitConfirm) -> Unit,
    onDismissConfirm: () -> Unit,
    onClose: () -> Unit,
    onAct: (HeadlessCockpitAct) -> Unit,
) {
    val trimmed = name.trim()
    val canSave = trimmed.isNotEmpty() && !view.vault.savingLoadout
    val submitSave = {
        if (canSave) {
            val targetSource = if (scope == CockpitLoadoutScope.ARMY) "army" else "account"
            val existsLocally = view.options.loadoutsLoaded && view.options.loadouts.any {
                it.source.equals(targetSource, ignoreCase = true) &&
                    it.name.trim().equals(trimmed, ignoreCase = true)
            }
            if (existsLocally) {
                onAskConfirm(CockpitConfirm.OverwriteLoadout(trimmed, scope, SystemClock.uptimeMillis()))
            } else {
                onAct(HeadlessCockpitAct.save_loadout(CockpitSaveLoadoutReq(trimmed, scope, replace = false)))
            }
        }
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(MaterialTheme.shapes.small)
            .background(Turu.Card)
            .border(1.dp, Turu.Accent, MaterialTheme.shapes.small)
            .padding(10.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = "Save currently equipped gear as loadout",
            style = MaterialTheme.typography.titleSmall,
            color = Turu.Text,
        )
        OutlinedTextField(
            value = name,
            onValueChange = onNameChange,
            placeholder = { Text("Loadout name (e.g. Solo, Farm)", maxLines = 1, overflow = TextOverflow.Ellipsis) },
            singleLine = true,
            shape = MaterialTheme.shapes.medium,
            colors = fieldColors(),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done, autoCorrectEnabled = false),
            keyboardActions = KeyboardActions(onDone = { submitSave() }),
            modifier = Modifier
                .fillMaxWidth()
                .onFocusChanged { onFieldFocus(it.isFocused) },
        )
        ConnectedChoice(
            options = listOf(CockpitLoadoutScope.ACCOUNT, CockpitLoadoutScope.ARMY),
            selected = scope,
            onPick = onScopeChange,
            modifier = Modifier.fillMaxWidth(),
        ) { option ->
            Text(
                text = if (option == CockpitLoadoutScope.ARMY) "Army" else "This account",
                style = MaterialTheme.typography.labelMedium,
                maxLines = 1,
            )
        }
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Button(
                onClick = submitSave,
                enabled = canSave,
                modifier = Modifier.heightIn(min = 48.dp),
            ) { Text(if (view.vault.savingLoadout) "Saving…" else "Save") }
            OutlinedButton(
                onClick = {
                    onDismissConfirm()
                    onClose()
                },
                modifier = Modifier.heightIn(min = 48.dp),
            ) { Text("Cancel") }
        }

        val serverOverwrite = view.vault.pendingLoadoutOverwrite?.takeIf { ow ->
            !saveLoadoutOpen || (ow.name.trim().equals(trimmed, ignoreCase = true) && ow.scope == scope)
        }
        when {
            serverOverwrite != null -> {
                val scopeLabel = if (serverOverwrite.scope == CockpitLoadoutScope.ARMY) "Army" else "this account"
                InlineConfirmStrip(
                    tint = Turu.Warning,
                    text = "Replace existing \"${serverOverwrite.name}\" in $scopeLabel?",
                    confirmLabel = "Replace",
                    cancelLabel = "Cancel",
                    confirmEnabled = serverOverwriteReady,
                    onConfirm = {
                        onDismissConfirm()
                        onAct(
                            HeadlessCockpitAct.save_loadout(
                                CockpitSaveLoadoutReq(serverOverwrite.name, serverOverwrite.scope, replace = true),
                            ),
                        )
                    },
                    onCancel = {
                        onDismissConfirm()
                        onAct(HeadlessCockpitAct.dismiss_loadout_overwrite)
                    },
                )
            }
            confirm is CockpitConfirm.OverwriteLoadout -> {
                val scopeLabel = if (confirm.scope == CockpitLoadoutScope.ARMY) "Army" else "this account"
                InlineConfirmStrip(
                    tint = Turu.Warning,
                    text = "Replace existing \"${confirm.name}\" in $scopeLabel?",
                    confirmLabel = "Replace",
                    cancelLabel = "Cancel",
                    confirmEnabled = confirmReady,
                    onConfirm = {
                        onDismissConfirm()
                        onAct(
                            HeadlessCockpitAct.save_loadout(
                                CockpitSaveLoadoutReq(confirm.name, confirm.scope, replace = true),
                            ),
                        )
                    },
                    onCancel = onDismissConfirm,
                )
            }
        }
    }
}

/** A row's words with its buttons at the end, or under them on a narrow cockpit or at large text. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun WordsAndActions(
    wide: Boolean,
    words: @Composable () -> Unit,
    actions: @Composable () -> Unit,
) {
    if (wide) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) { words() }
            actions()
        }
    } else {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            words()
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) { actions() }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun VaultItemCard(
    container: CockpitVaultContainer,
    item: CockpitVaultItem,
    wide: Boolean,
    busy: Boolean,
    scriptRunningName: String?,
    confirm: CockpitConfirm?,
    confirmReady: Boolean,
    onAskConfirm: (CockpitConfirm) -> Unit,
    onDismissConfirm: () -> Unit,
    onAct: (HeadlessCockpitAct) -> Unit,
) {
    val isBag = container == CockpitVaultContainer.BAG
    val canEquip = item.slot.isNotEmpty() && !item.equipped
    val moveLabel = if (isBag) "To Bank" else "To Bag"
    val moveEnabled = !busy && (!isBag || item.bankable)
    val stackText = when {
        item.maxStack > 1L -> "${formatCompactNumber(item.quantity)}/${formatCompactNumber(item.maxStack)}"
        item.quantity > 1L -> "x${formatCompactNumber(item.quantity)}"
        else -> ""
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(MaterialTheme.shapes.small)
            .background(Turu.Card)
            .border(1.dp, Turu.Edge.copy(alpha = 0.5f), MaterialTheme.shapes.small)
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        WordsAndActions(
            wide = wide,
            words = {
                Text(
                    text = item.name,
                    style = MaterialTheme.typography.bodyMedium,
                    color = Turu.Text,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                    itemVerticalAlignment = Alignment.CenterVertically,
                ) {
                    if (item.category.isNotEmpty()) {
                        Text(item.category, style = MaterialTheme.typography.labelSmall, color = Turu.Muted)
                    }
                    if (item.enhancementLabel.isNotEmpty()) {
                        StatePill(item.enhancementLabel, Turu.Accent)
                    }
                    if (stackText.isNotEmpty()) {
                        Text(
                            text = stackText,
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace).tabular(),
                            color = Turu.Muted,
                        )
                    }
                    if (item.ac) StatePill("AC", Turu.Warning)
                    if (item.member) StatePill("Member", Turu.Muted)
                    if (item.equipped) StatePill("Equipped", Turu.Success)
                }
            },
        ) {
            if (canEquip) {
                FilledTonalButton(
                    onClick = {
                        if (scriptRunningName != null) {
                            onAskConfirm(CockpitConfirm.EquipItem(container, item.id, item.name, SystemClock.uptimeMillis()))
                        } else {
                            onAct(
                                HeadlessCockpitAct.equip_item(
                                    CockpitVaultItemReq(container, item.id, item.name, stop = false),
                                ),
                            )
                        }
                    },
                    enabled = !busy,
                    contentPadding = PaddingValues(horizontal = 12.dp),
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text("Equip") }
            }
            if (isBag && !item.bankable && item.bankDisabledReason.isNotEmpty()) {
                Text(
                    text = item.bankDisabledReason,
                    style = MaterialTheme.typography.bodySmall,
                    color = Turu.Muted,
                    modifier = Modifier.widthIn(max = 200.dp),
                )
            } else {
                OutlinedButton(
                    onClick = {
                        if (scriptRunningName != null) {
                            onAskConfirm(CockpitConfirm.MoveItem(isBag, item.id, item.name, SystemClock.uptimeMillis()))
                        } else {
                            val req = CockpitVaultItemReq(container, item.id, item.name, stop = false)
                            onAct(
                                if (isBag) {
                                    HeadlessCockpitAct.move_item_to_bank(req)
                                } else {
                                    HeadlessCockpitAct.move_item_to_bag(req)
                                },
                            )
                        }
                    },
                    enabled = moveEnabled,
                    contentPadding = PaddingValues(horizontal = 12.dp),
                    modifier = Modifier.heightIn(min = 48.dp),
                ) { Text(moveLabel) }
            }
        }
        if (confirm is CockpitConfirm.EquipItem && confirm.container == container && confirm.id == item.id) {
            val running = scriptRunningName ?: "the running script"
            InlineConfirmStrip(
                tint = Turu.Danger,
                text = "Stop $running and equip \"${confirm.name}\"?",
                confirmLabel = "Stop & equip",
                cancelLabel = "Cancel",
                confirmEnabled = confirmReady,
                onConfirm = {
                    onDismissConfirm()
                    onAct(
                        HeadlessCockpitAct.equip_item(
                            CockpitVaultItemReq(container, confirm.id, confirm.name, stop = true),
                        ),
                    )
                },
                onCancel = onDismissConfirm,
            )
        }

        if (confirm is CockpitConfirm.MoveItem && confirm.toBank == isBag && confirm.id == item.id) {
            val running = scriptRunningName ?: "the running script"
            val verb = if (isBag) "bank" else "withdraw"
            val btn = if (isBag) "Stop & bank" else "Stop & withdraw"
            InlineConfirmStrip(
                tint = Turu.Danger,
                text = "Stop $running and $verb \"${confirm.name}\"?",
                confirmLabel = btn,
                cancelLabel = "Cancel",
                confirmEnabled = confirmReady,
                onConfirm = {
                    onDismissConfirm()
                    val req = CockpitVaultItemReq(container, confirm.id, confirm.name, stop = true)
                    onAct(
                        if (isBag) {
                            HeadlessCockpitAct.move_item_to_bank(req)
                        } else {
                            HeadlessCockpitAct.move_item_to_bag(req)
                        },
                    )
                },
                onCancel = onDismissConfirm,
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun OptionsAndLoadoutsSubPane(
    view: HeadlessCockpitView,
    wideRows: Boolean,
    saveLoadoutOpen: Boolean,
    saveLoadoutName: String,
    saveLoadoutScope: CockpitLoadoutScope,
    serverOverwriteReady: Boolean,
    confirm: CockpitConfirm?,
    confirmReady: Boolean,
    onToggleSaveLoadout: () -> Unit,
    onCloseSaveLoadout: () -> Unit,
    onSaveLoadoutNameChange: (String) -> Unit,
    onSaveLoadoutScopeChange: (CockpitLoadoutScope) -> Unit,
    onSaveNameFocus: (Boolean) -> Unit,
    onAskConfirm: (CockpitConfirm) -> Unit,
    onDismissConfirm: () -> Unit,
    onAct: (HeadlessCockpitAct) -> Unit,
    onOpenPage: (Page) -> Unit,
    modifier: Modifier = Modifier,
) {
    LazyColumn(
        modifier = modifier,
        contentPadding = PaddingValues(top = 2.dp, bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item(key = "options_header") {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        text = "Daily game options",
                        style = MaterialTheme.typography.titleSmall,
                        color = Turu.Text,
                        modifier = Modifier.weight(1f),
                    )
                    OutlinedButton(
                        onClick = { onOpenPage(Page.GameOptions) },
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("All options…") }
                }
                view.outcome?.takeIf { it.area == CockpitOutcomeArea.OPTIONS }?.let { OutcomeLine(it) }
            }
        }

        // Two to a line where they fit; the public rooms question takes the whole line under them.
        itemsIndexed(
            view.options.toggles.chunked(if (wideRows) 2 else 1),
            key = { i, line -> "opt_${line.first().key}_$i" },
        ) { _, line ->
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(IntrinsicSize.Max),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    for (toggle in line) {
                        OptionToggleCard(
                            toggle = toggle,
                            onToggle = { nextOn ->
                                if (toggle.warnOff && !nextOn) {
                                    onAskConfirm(CockpitConfirm.PublicRoomsOff(SystemClock.uptimeMillis()))
                                } else {
                                    if (toggle.warnOff && confirm is CockpitConfirm.PublicRoomsOff) onDismissConfirm()
                                    onAct(
                                        HeadlessCockpitAct.set_option(
                                            CockpitOptionReq(toggle.key, nextOn, confirmed = false),
                                        ),
                                    )
                                }
                            },
                            modifier = Modifier
                                .weight(1f)
                                .fillMaxHeight(),
                        )
                    }
                    if (wideRows && line.size == 1) Spacer(Modifier.weight(1f))
                }
                val asked = line.firstOrNull { it.warnOff }?.takeIf { confirm is CockpitConfirm.PublicRoomsOff }
                if (asked != null) {
                    val warning = view.options.publicRoomsWarning
                    InlineConfirmStrip(
                        tint = Turu.Warning,
                        text = "${warning.title} ${warning.text}",
                        confirmLabel = warning.confirm,
                        cancelLabel = warning.cancel,
                        confirmEnabled = confirmReady,
                        onConfirm = {
                            onDismissConfirm()
                            onAct(
                                HeadlessCockpitAct.set_option(
                                    CockpitOptionReq(asked.key, on = false, confirmed = true),
                                ),
                            )
                        },
                        onCancel = onDismissConfirm,
                    )
                }
            }
        }

        item(key = "divider_loadouts") { HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f)) }

        item(key = "loadouts_header") {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                    itemVerticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("Class and loadouts", style = MaterialTheme.typography.titleSmall, color = Turu.Text)
                    view.options.equippedClass?.let { cls -> StatePill(cls, Turu.Text) }
                    OutlinedButton(
                        onClick = onToggleSaveLoadout,
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text(if (saveLoadoutOpen) "Close save" else "Save loadout…") }
                    OutlinedButton(
                        onClick = { onOpenPage(Page.Loadouts) },
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) { Text("Loadouts…") }
                }
                view.outcome?.takeIf { it.area == CockpitOutcomeArea.LOADOUTS }?.let { OutcomeLine(it) }
            }
        }

        if (saveLoadoutOpen || view.vault.pendingLoadoutOverwrite != null) {
            item(key = "opts_save_loadout") {
                SaveLoadoutCard(
                    view = view,
                    saveLoadoutOpen = saveLoadoutOpen,
                    name = saveLoadoutName,
                    scope = saveLoadoutScope,
                    serverOverwriteReady = serverOverwriteReady,
                    confirm = confirm,
                    confirmReady = confirmReady,
                    onNameChange = onSaveLoadoutNameChange,
                    onScopeChange = onSaveLoadoutScopeChange,
                    onFieldFocus = onSaveNameFocus,
                    onAskConfirm = onAskConfirm,
                    onDismissConfirm = onDismissConfirm,
                    onClose = onCloseSaveLoadout,
                    onAct = onAct,
                )
            }
        }

        when {
            !view.options.loadoutsLoaded -> item(key = "loadouts_loading") {
                Text("Loading saved loadouts…", style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
            }
            view.options.loadouts.isEmpty() -> item(key = "loadouts_empty") {
                Text(
                    "No saved loadouts for this character. Use Save loadout… or open Loadouts… to save your current gear.",
                    style = MaterialTheme.typography.bodySmall,
                    color = Turu.Muted,
                )
            }
            else -> itemsIndexed(view.options.loadouts, key = { i, l -> "loadout_${l.id}_$i" }) { _, loadout ->
                val askingStop = (confirm as? CockpitConfirm.EquipLoadout)?.id == loadout.id
                LoadoutCard(
                    loadout = loadout,
                    equipping = view.options.equipping || view.vault.busy,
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
    wide: Boolean,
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
            .background(Turu.Card)
            .border(1.dp, Turu.Edge.copy(alpha = 0.5f), MaterialTheme.shapes.small)
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        WordsAndActions(
            wide = wide,
            words = {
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
            },
        ) {
            if (quest.completable) {
                if (pickedId != null) {
                    var menuOpen by remember(quest.id) { mutableStateOf(false) }
                    val pickedName = quest.rewards.firstOrNull { it.id == pickedId }?.name ?: "Reward"
                    Box {
                        OutlinedButton(
                            onClick = { menuOpen = true },
                            contentPadding = PaddingValues(start = 12.dp, end = 6.dp),
                            modifier = Modifier
                                .widthIn(max = 200.dp)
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
private fun OptionToggleCard(toggle: CockpitOption, onToggle: (Boolean) -> Unit, modifier: Modifier = Modifier) {
    Row(
        modifier = modifier
            .clip(MaterialTheme.shapes.small)
            .background(Turu.Card)
            .border(1.dp, Turu.Edge.copy(alpha = 0.5f), MaterialTheme.shapes.small)
            .toggleable(value = toggle.on, role = Role.Switch, onValueChange = onToggle)
            .heightIn(min = 56.dp)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(toggle.label, style = MaterialTheme.typography.bodyMedium, color = Turu.Text)
            if (toggle.description.isNotEmpty()) {
                Text(toggle.description, style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
            }
        }
        Switch(checked = toggle.on, onCheckedChange = null)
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
            .background(Turu.Card)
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
private fun StatusDot(color: Color, modifier: Modifier = Modifier) {
    Box(
        modifier = modifier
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
private fun Metric(label: String, value: String, modifier: Modifier = Modifier) {
    Column(modifier) {
        Text(
            text = value,
            style = MaterialTheme.typography.titleMedium.tabular(),
            color = Turu.Text,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = Turu.Muted,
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
                style = MaterialTheme.typography.labelMedium,
                color = Turu.Muted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            Spacer(Modifier.width(6.dp))
            Text(
                text = valueText,
                style = MaterialTheme.typography.labelMedium.tabular(),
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
    // Asked under a row at the list's foot, its buttons would open out of sight.
    val shown = remember { BringIntoViewRequester() }
    LaunchedEffect(Unit) { shown.bringIntoView() }
    FlowRow(
        modifier = Modifier
            .fillMaxWidth()
            .bringIntoViewRequester(shown)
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
