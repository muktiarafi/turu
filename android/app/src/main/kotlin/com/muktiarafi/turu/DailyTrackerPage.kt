package com.muktiarafi.turu

import android.util.Log
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Star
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
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import com.muktiarafi.turu.models.Api
import com.muktiarafi.turu.models.CadenceView
import com.muktiarafi.turu.models.CategoryView
import com.muktiarafi.turu.models.DailyTrackerAct
import com.muktiarafi.turu.models.DailyTrackerView
import com.muktiarafi.turu.models.QuestNameAnswer
import com.muktiarafi.turu.models.QuestStatusView
import com.muktiarafi.turu.models.Tint
import com.muktiarafi.turu.models.TrackedQuestView
import kotlinx.coroutines.delay
import kotlinx.serialization.json.Json

internal enum class TrackerCadenceTab(val label: String) {
    All("All"),
    Daily("Daily"),
    Weekly("Weekly"),
    Ultra("Ultra"),
}

/**
 * Plugins > Daily Tracker for the tab on screen (`turu_frontend::models::daily_tracker`): tracks
 * daily, weekly, and ultra boss quests, persists customizations, and launches or queues scripts.
 *
 * Holds filter and Add Custom Quest draft state across navigation pushes (such as opening Search
 * Scripts via [ScriptPick]).
 */
class DailyTrackerPanel {
    var view by mutableStateOf<DailyTrackerView?>(null)
        private set
    var error by mutableStateOf<String?>(null)
        private set

    /** The snackbar: a quest hidden or a custom quest removed, with Undo. */
    var notice by mutableStateOf<Notice?>(null)

    // UI filter state kept across Search Scripts navigation
    internal var cadenceTab by mutableStateOf(TrackerCadenceTab.All)
    var search by mutableStateOf("")
    var hideDone by mutableStateOf(false)
    var showHidden by mutableStateOf(false)
    var collapsed by mutableStateOf(emptySet<CategoryView>())
    var looExpandedOverride by mutableStateOf<Boolean?>(null)

    // Add Custom Quest draft state kept across Search Scripts navigation
    var addingCustom by mutableStateOf(false)
    var customId by mutableStateOf("")
    var customName by mutableStateOf("")
    var customWeekly by mutableStateOf(false)
    var customMemberOnly by mutableStateOf(false)
    var customScript by mutableStateOf("")
    var customError by mutableStateOf<String?>(null)

    private var client: ModelClient? = null
    private var following: ShellTab? = null
    private val json = Json { ignoreUnknownKeys = true }

    fun follow(tab: ShellTab?) {
        if (tab?.id == following?.id && tab?.api == following?.api && client != null) return
        client?.act(Api.dailyTracker, DailyTrackerAct.close)
        following = tab
        client?.stop()
        client = null
        view = null
        error = null
        // An Undo left from the page before would act on whichever tab the panel follows next.
        notice = null
        val api = tab?.api ?: return
        val token = tab.token ?: return
        client = ModelClient(
            api, token, models = listOf(Api.dailyTracker), logs = emptyList(),
            onView = { _, text ->
                runCatching { json.decodeFromString<DailyTrackerView>(text) }
                    .onSuccess { view = it }
                    .onFailure { Log.e(ModelClient.TAG, "/models/daily-tracker doesn't decode: $it") }
            },
            onLog = { _, _, _ -> },
        ).also {
            it.start()
            it.act(Api.dailyTracker, DailyTrackerAct.open)
        }
    }

    fun act(action: DailyTrackerAct, onDone: (String?) -> Unit = {}) {
        error = null
        client?.act(Api.dailyTracker, action) {
            error = it
            onDone(it)
        }
    }

    /** Periodic background refresh: preserves any active error banner and `failed_load_ids`. */
    fun autoRefresh() {
        client?.act(Api.dailyTracker, DailyTrackerAct.auto_refresh)
    }

    fun lookupQuestName(id: Long, onResult: (String?, String?) -> Unit) {
        val c = client ?: return onResult(null, "This tab is still starting up")
        var found: String? = null
        c.act(Api.dailyTracker, DailyTrackerAct.lookup_quest_name(id), QuestNameAnswer.serializer(), { found = it.name }) { failed ->
            onResult(found, failed)
        }
    }

    fun resetCustomForm() {
        customId = ""
        customName = ""
        customWeekly = false
        customMemberOnly = false
        customScript = ""
        customError = null
        addingCustom = false
    }
}

private fun TrackerCadenceTab.matches(q: TrackedQuestView): Boolean = when (this) {
    TrackerCadenceTab.All -> true
    TrackerCadenceTab.Daily -> q.cadence == CadenceView.DAILY && q.category != CategoryView.ULTRADAILY
    TrackerCadenceTab.Weekly -> q.cadence == CadenceView.WEEKLY && q.category != CategoryView.ULTRAWEEKLY
    TrackerCadenceTab.Ultra -> q.category == CategoryView.ULTRADAILY || q.category == CategoryView.ULTRAWEEKLY
}

private fun CategoryView.label(): String = when (this) {
    CategoryView.RESOURCES -> "Resources & Misc"
    CategoryView.CLASSES -> "Classes & Factions"
    CategoryView.LORDOFORDER -> "Lord of Order"
    CategoryView.ULTRADAILY -> "Ultra Bosses (Daily)"
    CategoryView.ULTRAWEEKLY -> "Ultra Bosses (Weekly)"
    CategoryView.CUSTOM -> "Custom"
}

private fun tintColor(tint: Tint): Color = when (tint) {
    Tint.PLAIN -> Turu.Text
    Tint.MUTED -> Turu.Muted
    Tint.SUCCESS -> Turu.Success
    Tint.WARNING -> Turu.Warning
    Tint.DANGER -> Turu.Danger
}

private const val AUTO_REFRESH_MS = 5L * 60L * 1000L

/**
 * Plugins > Daily Tracker (docs/UI.md, "Android, as built", Daily Tracker): 440 dp side panel
 * showing remaining dailies, weeklies, and ultras with Refresh, Queue remaining, Search Scripts
 * picking, and an inline pushed Add Custom Quest sub-page.
 */
@Composable
fun DailyTrackerPage(state: ShellState, panel: DailyTrackerPanel, fullWindow: () -> Unit) {
    DisposableEffect(Unit) { onDispose { panel.follow(null) } }
    LaunchedEffect(state.tabs.active?.id, state.tabs.active?.api) { panel.follow(state.tabs.active) }

    val view = panel.view

    val lifecycle = LocalLifecycleOwner.current.lifecycle

    // Periodic 5-minute refresh while the page is open, started, and logged in.
    LaunchedEffect(view?.loggedIn, lifecycle) {
        if (view?.loggedIn == true) {
            lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
                while (true) {
                    delay(AUTO_REFRESH_MS)
                    panel.autoRefresh()
                }
            }
        }
    }

    // Reset showHidden once no hidden quests remain.
    LaunchedEffect(view?.hiddenCount) {
        if (view != null && view.hiddenCount == 0u) {
            panel.showHidden = false
        }
    }

    // Consume a script picked from Search Scripts for the Add Custom Quest form.
    LaunchedEffect(state.dailyCustomScript) {
        val picked = state.dailyCustomScript
        if (picked != null) {
            panel.customScript = picked
            panel.addingCustom = true
            state.dailyCustomScript = null
        }
    }

    if (panel.addingCustom) {
        BackHandler { panel.addingCustom = false }
        AddCustomQuestSubPage(
            idText = panel.customId,
            onIdChange = { panel.customId = it; panel.customError = null },
            name = panel.customName,
            onNameChange = { panel.customName = it; panel.customError = null },
            weekly = panel.customWeekly,
            onWeeklyChange = { panel.customWeekly = it },
            memberOnly = panel.customMemberOnly,
            onMemberOnlyChange = { panel.customMemberOnly = it },
            script = panel.customScript,
            onScriptChange = { panel.customScript = it },
            error = panel.customError,
            onLookup = {
                val id = panel.customId.trim().toLongOrNull()
                if (id == null || id <= 0) {
                    panel.customError = "Enter a positive quest ID first"
                } else {
                    panel.lookupQuestName(id) { found, failed ->
                        if (failed != null) panel.customError = failed
                        else if (found != null) { panel.customName = found; panel.customError = null }
                        else panel.customError = "Not found in QuestData.json (enter a name manually)"
                    }
                }
            },
            onPickScript = {
                state.scriptPick = ScriptPick.DailyTrackerCustom
                state.push(Page.Search)
            },
            onCancel = { panel.addingCustom = false; panel.customError = null },
            onSave = {
                val id = panel.customId.trim().toLongOrNull()
                if (id == null || id <= 0) {
                    panel.customError = "Enter a valid numeric quest ID"
                } else {
                    val cadence = if (panel.customWeekly) CadenceView.WEEKLY else CadenceView.DAILY
                    val script = panel.customScript.trim().takeIf { it.isNotEmpty() }
                    panel.act(DailyTrackerAct.add_custom(id, panel.customName, cadence, script, panel.customMemberOnly)) { failed ->
                        if (failed != null) {
                            panel.customError = failed
                        } else {
                            panel.resetCustomForm()
                        }
                    }
                }
            },
        )
        return
    }

    Box(Modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize()) {
            // Whose quests these are: the page follows the tab on screen, and with several accounts
            // open the list alone doesn't say which.
            PageBar("Daily Tracker", onBack = { state.back() }, subtitle = state.tabs.active?.label) {
                IconButton(
                    onClick = { panel.act(DailyTrackerAct.refresh) },
                    enabled = view?.loggedIn == true && view.refreshing == false,
                ) {
                    if (view?.refreshing == true) {
                        CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = Turu.Accent)
                    } else {
                        Icon(Icons.Rounded.Refresh, contentDescription = "Refresh quests")
                    }
                }
                FullWindowMenu("View Daily Tracker in the desktop window", fullWindow) { close ->
                    DropdownMenuItem(
                        text = { Text("Add custom quest") },
                        leadingIcon = { Icon(Icons.Rounded.Add, contentDescription = null) },
                        onClick = { close(); panel.addingCustom = true },
                    )
                    if (view != null && view.hiddenCount > 0u) {
                        DropdownMenuItem(
                            text = { Text(if (panel.showHidden) "Hide hidden quests" else "Show hidden (${view.hiddenCount})") },
                            onClick = { close(); panel.showHidden = !panel.showHidden },
                        )
                        DropdownMenuItem(
                            text = { Text("Unhide all quests") },
                            onClick = { close(); panel.showHidden = false; panel.act(DailyTrackerAct.unhide_all) },
                        )
                    }
                    // Full window follows, except in a protocol tab (FullWindowMenu leaves it out there).
                    if (!LocalProtocolTab.current) HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f))
                }
            }

            if (view == null) {
                val down = state.tabs.active?.down != null || state.tabs.active?.api == null
                Text(
                    if (down) "This tab is restarting. Daily Tracker will be right back." else "Loading…",
                    color = Turu.Muted,
                    modifier = Modifier.padding(20.dp),
                )
                return@Column
            }

            // Everything under the bar scrolls with the quests (docs/UI.md, Cosmetics: "a landscape
            // phone has no height to pin them"); pinned, it left one quest row on screen. Nothing steps
            // aside for the keyboard: rows added back above the search when it closes would leave the
            // list scrolled past them.
            val bannerText = panel.error ?: view.note?.text
            val bannerColor = if (panel.error != null) Turu.Danger else view.note?.tint?.let(::tintColor) ?: Turu.Muted

            val query = panel.search.trim().lowercase()
            val categories = CategoryView.entries
            val grouped = categories.mapNotNull { cat ->
                val rows = view.quests.filter { q ->
                    q.category == cat &&
                        (panel.showHidden || !q.hidden) &&
                        panel.cadenceTab.matches(q) &&
                        (query.isEmpty() || q.name.lowercase().contains(query) || q.id.toString().contains(query)) &&
                        !(panel.hideDone && view.loggedIn && q.status == QuestStatusView.COMPLETED)
                }
                if (rows.isEmpty()) null else cat to rows
            }

            LazyColumn(
                modifier = Modifier.weight(1f).fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                item(key = "summary") { SummaryRow(view) { panel.act(DailyTrackerAct.queue_remaining(null)) } }
                if (bannerText != null) {
                    item(key = "note") { NoteBanner(bannerText, bannerColor) { panel.act(DailyTrackerAct.dismiss) } }
                }
                item(key = "search") {
                    OutlinedTextField(
                        value = panel.search,
                        onValueChange = { panel.search = it },
                        placeholder = { Text("Search quests…") },
                        leadingIcon = { Icon(Icons.Rounded.Search, contentDescription = null) },
                        trailingIcon = if (panel.search.isNotEmpty()) {
                            { IconButton(onClick = { panel.search = "" }) { Icon(Icons.Rounded.Close, contentDescription = "Clear search") } }
                        } else null,
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp),
                    )
                }
                // The cadence filters and Hide done as one row of chips, in place of the window's
                // All/Daily/Weekly/Ultra tabs: the headings already group the quests, so the tabs only
                // narrow them. Tapping the chosen cadence again shows them all.
                item(key = "filters") {
                    FlowRow(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        TrackerCadenceTab.entries.filter { it != TrackerCadenceTab.All }.forEach { cadence ->
                            FilterOption(cadence.label, panel.cadenceTab == cadence) {
                                panel.cadenceTab = if (panel.cadenceTab == cadence) TrackerCadenceTab.All else cadence
                            }
                        }
                        FilterOption("Hide done", panel.hideDone) { panel.hideDone = !panel.hideDone }
                    }
                }
                if (grouped.isEmpty()) {
                    item {
                        val emptyMsg = if (panel.hideDone && view.loggedIn && view.remainingCount == 0u) {
                            "All tracked quests are complete."
                        } else {
                            "No quests match the current filter."
                        }
                        Text(emptyMsg, color = Turu.Muted, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(20.dp))
                    }
                }
                grouped.forEach { (category, rows) ->
                    val isLoo = category == CategoryView.LORDOFORDER
                    val isExpanded = if (isLoo) {
                        panel.looExpandedOverride ?: !view.looDone
                    } else {
                        category !in panel.collapsed
                    }
                    // Sticky, so a scrolled row keeps its category in view.
                    stickyHeader(key = "header-${category.name}") {
                        CategoryHeader(
                            category = category,
                            view = view,
                            rows = rows,
                            expanded = isExpanded,
                            onToggle = {
                                if (isLoo) panel.looExpandedOverride = !isExpanded
                                else panel.collapsed = if (isExpanded) panel.collapsed + category else panel.collapsed - category
                            },
                            onRunLoo = { panel.act(DailyTrackerAct.run_lord_of_order) },
                            onQueueCategory = { panel.act(DailyTrackerAct.queue_remaining(category)) },
                        )
                    }
                    if (isExpanded) {
                        items(rows, key = { "quest-${it.id}" }) { q ->
                            QuestRow(
                                q = q,
                                view = view,
                                showRun = !isLoo,
                                onRun = { panel.act(DailyTrackerAct.run_quest(q.id)) },
                                onQueue = { panel.act(DailyTrackerAct.queue_quest(q.id)) },
                                onPickScript = {
                                    state.scriptPick = ScriptPick.DailyTrackerQuest(q.id, q.name)
                                    state.push(Page.Search)
                                },
                                onResetScript = { panel.act(DailyTrackerAct.set_script_override(q.id, null)) },
                                onTogglePin = { panel.act(DailyTrackerAct.toggle_pin(q.id)) },
                                onToggleHide = {
                                    panel.act(DailyTrackerAct.set_hidden(q.id, !q.hidden)) { failed ->
                                        if (failed == null && !q.hidden) {
                                            panel.notice = Notice("Hid “${q.name}”") { panel.act(DailyTrackerAct.set_hidden(q.id, false)) }
                                        }
                                    }
                                },
                                onRemove = {
                                    // As the window, Remove doesn't ask; Undo adds it back as it was
                                    // (its pin and hidden state aside).
                                    panel.act(DailyTrackerAct.remove_custom(q.id)) { failed ->
                                        if (failed == null) {
                                            panel.notice = Notice("Removed “${q.name}”") {
                                                panel.act(DailyTrackerAct.add_custom(q.id, q.name, q.cadence, q.script, q.memberOnly))
                                            }
                                        }
                                    }
                                },
                            )
                        }
                    }
                }
                item { Spacer(Modifier.height(16.dp)) }
            }
        }
        NoticeHost(panel.notice, Modifier.align(Alignment.BottomCenter).padding(bottom = 8.dp)) { panel.notice = null }
    }
}

/** What's left today, with Queue remaining (and why it rests) beside it. */
@Composable
private fun SummaryRow(view: DailyTrackerView, onQueueRemaining: () -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Column(Modifier.weight(1f).padding(end = 8.dp)) {
            val summary = when {
                !view.loggedIn -> "Logged out"
                view.refreshing && !view.checked -> "Checking quests…"
                view.remainingCount == 0u && view.checked -> "All done · ${view.completedCount} completed"
                else -> "${view.remainingCount} left · ${view.completedCount} done"
            }
            Text(summary, style = MaterialTheme.typography.titleSmall, color = Turu.Text)
            // Logged out, one line says why Queue remaining rests and what still works.
            val why = if (!view.loggedIn) {
                "Log in to check progress. You can still edit the list."
            } else {
                view.queueRemaining.reason.takeIf { !view.queueRemaining.enabled }.orEmpty()
            }
            if (why.isNotEmpty()) {
                Text(
                    why,
                    style = MaterialTheme.typography.bodySmall,
                    color = Turu.Muted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        FilledTonalButton(
            onClick = onQueueRemaining,
            enabled = view.queueRemaining.enabled,
            modifier = Modifier.heightIn(min = 48.dp),
        ) {
            Text("Queue remaining")
        }
    }
}

/** A filter chip as Accounts' and App Options' are: the accent's tint when on. */
@Composable
private fun FilterOption(label: String, selected: Boolean, onClick: () -> Unit) {
    FilterChip(
        selected = selected,
        onClick = onClick,
        label = { Text(label, maxLines = 1) },
        colors = FilterChipDefaults.filterChipColors(
            selectedContainerColor = Turu.AccentTint,
            selectedLabelColor = Turu.Text,
            labelColor = Turu.Muted,
        ),
        border = FilterChipDefaults.filterChipBorder(
            enabled = true,
            selected = selected,
            borderColor = Turu.Edge,
            selectedBorderColor = Turu.Accent.copy(alpha = 0.6f),
        ),
    )
}

/** The model's note, or the last action's error in red, with a dismiss. */
@Composable
private fun NoteBanner(text: String, color: Color, onDismiss: () -> Unit) {
    Surface(
        color = Turu.Card,
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, Turu.Edge),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp),
    ) {
        Row(
            modifier = Modifier.padding(start = 12.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(text, style = MaterialTheme.typography.bodySmall, color = color, modifier = Modifier.weight(1f))
            IconButton(onClick = onDismiss) {
                Icon(Icons.Rounded.Close, contentDescription = "Dismiss", tint = Turu.Muted)
            }
        }
    }
}

@Composable
private fun CategoryHeader(
    category: CategoryView,
    view: DailyTrackerView,
    rows: List<TrackedQuestView>,
    expanded: Boolean,
    onToggle: () -> Unit,
    onRunLoo: () -> Unit,
    onQueueCategory: () -> Unit,
) {
    val isLoo = category == CategoryView.LORDOFORDER
    val activeRows = rows.filter { !it.hidden && !it.memberLocked }
    val doneCount = activeRows.count { it.status == QuestStatusView.COMPLETED }
    val runnableCount = activeRows.count { it.status == QuestStatusView.INCOMPLETE && it.script != null }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(Turu.Panel) // sticky: the rows scroll under it
            .clickable(onClick = onToggle)
            .padding(horizontal = 12.dp, vertical = 6.dp)
            .heightIn(min = 48.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            if (expanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
            contentDescription = if (expanded) "Collapse" else "Expand",
            tint = Turu.Muted,
        )
        Spacer(Modifier.width(6.dp))
        Text(
            category.label(),
            style = MaterialTheme.typography.titleSmall,
            color = if (isLoo && view.looDone) Turu.Muted else Turu.Accent,
            modifier = Modifier.weight(1f),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (view.loggedIn) {
            val badge = if (isLoo) {
                if (view.looDone) "${view.looCompleted}/${view.looTotal} Done" else "${view.looCompleted}/${view.looTotal}"
            } else {
                "$doneCount/${activeRows.size}"
            }
            val badgeColor = if ((isLoo && view.looDone) || (!isLoo && activeRows.isNotEmpty() && doneCount == activeRows.size)) Turu.Success else Turu.Muted
            Text(badge, style = MaterialTheme.typography.labelMedium, color = badgeColor, modifier = Modifier.padding(horizontal = 8.dp))
        }
        if (isLoo && !view.looDone) {
            OutlinedButton(
                onClick = onRunLoo,
                enabled = view.runControl.enabled,
                modifier = Modifier.heightIn(min = 48.dp),
            ) { Text("Run") }
        } else if (!isLoo && runnableCount >= 2) {
            TextButton(
                onClick = onQueueCategory,
                enabled = view.queueRemaining.enabled,
                modifier = Modifier.heightIn(min = 48.dp),
            ) { Text("Queue") }
        }
    }
}

@Composable
private fun QuestRow(
    q: TrackedQuestView,
    view: DailyTrackerView,
    showRun: Boolean,
    onRun: () -> Unit,
    onQueue: () -> Unit,
    onPickScript: () -> Unit,
    onResetScript: () -> Unit,
    onTogglePin: () -> Unit,
    onToggleHide: () -> Unit,
    onRemove: () -> Unit,
) {
    val dimmed = q.hidden || q.memberLocked || (view.loggedIn && (q.status == QuestStatusView.COMPLETED || q.status == QuestStatusView.LOCKED))
    var menuOpen by remember { mutableStateOf(false) }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 16.dp, end = 4.dp, top = 2.dp, bottom = 2.dp)
            .heightIn(min = 48.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (q.pinned) {
            Icon(
                Icons.Rounded.Star,
                contentDescription = "Pinned",
                tint = Turu.Accent,
                modifier = Modifier.padding(end = 4.dp).size(16.dp),
            )
        }
        Column(Modifier.weight(1f).padding(end = 8.dp)) {
            Text(
                q.name,
                style = MaterialTheme.typography.bodyMedium,
                color = if (dimmed) Turu.Muted else Turu.Text,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            val meta = buildString {
                append("#${q.id}")
                if (q.memberOnly) append(" · Mem")
                if (q.hidden) append(" · Hidden")
                if (q.script != null) append(" · ${q.script.substringAfterLast('/')}")
            }
            Text(
                meta,
                style = MaterialTheme.typography.bodySmall,
                color = Turu.Muted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }

        if (view.loggedIn) {
            val (label, color) = when {
                q.memberLocked -> "Member" to Turu.Muted
                q.status == QuestStatusView.COMPLETED -> "Done" to Turu.Success
                q.status == QuestStatusView.INCOMPLETE -> "Left" to Turu.Warning
                q.status == QuestStatusView.CHECKING -> "Checking" to Turu.Muted
                q.status == QuestStatusView.LOCKED -> "Locked" to Turu.Muted
                else -> "Unknown" to Turu.Warning
            }
            Surface(
                color = Turu.Inset,
                shape = MaterialTheme.shapes.small,
                border = BorderStroke(1.dp, color.copy(alpha = 0.55f)),
                modifier = Modifier.padding(end = 6.dp),
            ) {
                Text(
                    label,
                    style = MaterialTheme.typography.labelMedium,
                    color = color,
                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                )
            }
        }

        if (showRun && view.loggedIn && !q.memberLocked && !q.hidden && q.status == QuestStatusView.INCOMPLETE && q.script != null) {
            TextButton(
                onClick = onRun,
                enabled = view.runControl.enabled,
                modifier = Modifier.heightIn(min = 48.dp),
            ) { Text("Run") }
        }

        Box {
            IconButton(onClick = { menuOpen = true }) {
                Icon(Icons.Rounded.MoreVert, contentDescription = "Quest actions", tint = Turu.Muted)
            }
            DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                if (q.script != null) {
                    DropdownMenuItem(
                        text = { Text("Queue in Scheduler") },
                        enabled = view.queueControl.enabled,
                        onClick = { menuOpen = false; onQueue() },
                    )
                }
                DropdownMenuItem(
                    text = { Text("Search scripts…") },
                    onClick = { menuOpen = false; onPickScript() },
                )
                if (q.scriptOverridden) {
                    DropdownMenuItem(
                        text = { Text("Reset script") },
                        onClick = { menuOpen = false; onResetScript() },
                    )
                }
                HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f))
                DropdownMenuItem(
                    text = { Text(if (q.pinned) "Unpin" else "Pin to top") },
                    onClick = { menuOpen = false; onTogglePin() },
                )
                DropdownMenuItem(
                    text = { Text(if (q.hidden) "Unhide" else "Hide") },
                    onClick = { menuOpen = false; onToggleHide() },
                )
                if (q.custom) {
                    DropdownMenuItem(
                        text = { Text("Remove custom quest", color = Turu.Danger) },
                        onClick = { menuOpen = false; onRemove() },
                    )
                }
            }
        }
    }
}

@Composable
private fun AddCustomQuestSubPage(
    idText: String,
    onIdChange: (String) -> Unit,
    name: String,
    onNameChange: (String) -> Unit,
    weekly: Boolean,
    onWeeklyChange: (Boolean) -> Unit,
    memberOnly: Boolean,
    onMemberOnlyChange: (Boolean) -> Unit,
    script: String,
    onScriptChange: (String) -> Unit,
    error: String?,
    onLookup: () -> Unit,
    onPickScript: () -> Unit,
    onCancel: () -> Unit,
    onSave: () -> Unit,
) {
    Column(Modifier.fillMaxSize()) {
        PageBar("Add custom quest", onBack = onCancel) {
            TextButton(onClick = onSave, modifier = Modifier.heightIn(min = 48.dp)) {
                Text("Add")
            }
        }
        Column(
            modifier = Modifier
                .weight(1f)
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = idText,
                    onValueChange = onIdChange,
                    label = { Text("Quest ID") },
                    singleLine = true,
                    // The keyboard's action looks the name up, as Lookup does.
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Search),
                    keyboardActions = KeyboardActions(onSearch = { onLookup() }),
                    modifier = Modifier.weight(1f),
                )
                OutlinedButton(onClick = onLookup, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text("Lookup")
                }
            }
            // Under the ID, which every error here is about, so it shows above the keyboard. One
            // Add, the bar's, for the same reason.
            if (error != null) {
                Text(error, style = MaterialTheme.typography.bodySmall, color = Turu.Danger)
            }

            OutlinedTextField(
                value = name,
                onValueChange = onNameChange,
                label = { Text("Quest name") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )

            Row(
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text("Weekly quest", style = MaterialTheme.typography.bodyMedium, color = Turu.Text)
                Switch(checked = weekly, onCheckedChange = onWeeklyChange)
            }

            Row(
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text("Member only", style = MaterialTheme.typography.bodyMedium, color = Turu.Text)
                Switch(checked = memberOnly, onCheckedChange = onMemberOnlyChange)
            }

            OutlinedTextField(
                value = script,
                onValueChange = onScriptChange,
                label = { Text("Script (optional)") },
                placeholder = { Text("e.g. dailies/CryptoToken.ts") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedButton(onClick = onPickScript, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                Text("Search scripts…")
            }

        }
    }
}
