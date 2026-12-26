package com.muktiarafi.turu

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.MutableTransitionState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.muktiarafi.turu.models.SlotMode

/** Whether the active tab runs the Flashless Protocol backend (no egui / Flash Full window). */
val LocalProtocolTab = compositionLocalOf { false }

/** What the panel's screens ask of the shell. */
class TabActions(
    val select: (Int) -> Unit,
    val close: (Int) -> Unit,
    /** Starts a tab held after kills for memory again, logged in and with its script (`memory_kills`). */
    val startAgain: (Int) -> Unit,
    /** A new tab at the game's login screen. */
    val blank: () -> Unit,
    /** Turu's memory and CPU (the Tabs page's line, Usage). */
    val usage: UsageMonitor,
    val accounts: AccountsPanel,
    val scripts: ScriptsPanel,
    /** One of the slot's egui windows, by its key (`Windows::open`). */
    val window: (String) -> Unit,
    val hideRail: () -> Unit,
    /** Opens the bank (the rail's Bank, for More while the rail has folded it). */
    val bank: () -> Unit,
    val search: SearchPanel,
    val gameOptions: GameOptionsPanel,
    val appOptions: AppOptionsPanel,
    val coreBots: CoreBotsPanel,
    val scheduler: SchedulerPanel,
    val crashes: CrashesPanel,
    val army: ArmyPanel,
    val notifications: NotificationsPanel,
    val stats: StatsPanel,
    val drops: DropsPanel,
    val skills: SkillsPanel,
    val loadouts: LoadoutsPanel,
    val fastTravel: FastTravelPanel,
    val butler: ButlerPanel,
    val cosmetics: CosmeticsPanel,
    val dailyTracker: DailyTrackerPanel,
    val runtime: RuntimePanel,
    val notifyDrop: NotifyDropPanel,
    val update: UpdatePanel,
    val loader: LoaderPanel,
    val grabber: GrabberPanel,
    val junk: JunkPanel,
    val console: ConsolePanel,
    val scriptOptions: ScriptOptionsPanel,
    val armyTravel: ArmyTravelPanel,
    val armyClient: ArmyClientPanel,
    val packetLogger: PacketPanel<com.muktiarafi.turu.models.PacketLoggerView, com.muktiarafi.turu.models.PacketLoggerAct>,
    val spammer: PacketPanel<com.muktiarafi.turu.models.SpammerView, com.muktiarafi.turu.models.SpammerAct>,
    val interceptor: PacketPanel<com.muktiarafi.turu.models.InterceptorView, com.muktiarafi.turu.models.InterceptorAct>,
)

/** The panel's width, beside the rail (docs/UI.md, "Tab panel"). */
private val PanelWidth = 320.dp

/** Pages whose rows need more room than a list of tabs. */
private val widePages = setOf(Page.More, Page.Search, Page.GameOptions, Page.AppOptions, Page.CoreBots, Page.Scheduler, Page.Army, Page.Notifications, Page.Stats, Page.CurrentDrops, Page.Skills, Page.Loadouts, Page.FastTravel, Page.Butler, Page.Cosmetics, Page.DailyTracker, Page.Runtime, Page.NotifyDrop, Page.Loader, Page.Grabber, Page.JunkItems, Page.Console, Page.PacketLogger, Page.Spammer, Page.Interceptor, Page.ArmyTravel, Page.ScriptOptions, Page.Usage)

/**
 * The Tabs item at the top of the rail (64 x 52 dp, plus the cutout's inset): the tab on screen's
 * avatar with its status dot, how many tabs are open, the count turning amber while another tab
 * waits for you and red while one dropped out of the game.
 */
@Composable
fun TabsItemContent(state: ShellState, onClick: () -> Unit) {
    val tabs = state.tabs
    val active = tabs.active
    val description = buildString {
        append("Tabs, ${tabs.tabs.size} open")
        active?.let { append(", on screen: ${it.label}") }
        if (tabs.othersDropped) append(", a tab is disconnected")
        else if (tabs.othersNeedYou) append(", a tab waits for you")
    }
    val selected = state.open && (state.page == Page.Tabs || state.page == Page.NewTab)
    // Its highlight grows out from the middle as the rail items' pills do (the theme's spring).
    val grow by animateFloatAsState(if (selected) 1f else 0f, MaterialTheme.motionScheme.fastSpatialSpec(), label = "tabs item")
    Column(
        Modifier
            .padding(top = 8.dp)
            .width(56.dp)
            .height(railItemHeight())
            .clip(MaterialTheme.shapes.medium)
            .drawBehind {
                if (grow > 0f) scale(scaleX = grow, scaleY = 1f) { drawRect(Turu.RailSelected.copy(alpha = grow.coerceIn(0f, 1f))) }
            }
            .semantics { contentDescription = description }
            .selectable(selected = selected, role = Role.Tab, onClick = onClick),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Box(contentAlignment = Alignment.Center) {
            Avatar(active?.label ?: "", size = 32.dp, tab = active)
            if (tabs.tabs.size > 1) {
                // The count stays; its colour says another tab needs you.
                val (fill, ink) = when {
                    tabs.othersDropped -> Turu.Danger to Color.White
                    tabs.othersNeedYou -> Turu.Warning to Turu.Panel
                    else -> Turu.Accent to Color.White
                }
                Box(
                    Modifier
                        .align(Alignment.TopEnd)
                        // Clear of the avatar's letters: over its edge, not its face.
                        .offset(x = 8.dp, y = (-1).dp)
                        .size(16.dp)
                        .clip(CircleShape)
                        .background(fill),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        "${tabs.tabs.size}",
                        color = ink,
                        // impeccable-disable-next-line tiny-text: a badge's count, sized to the 16-dp badge whatever the font scale
                        fontSize = (10f / LocalDensity.current.fontScale).sp,
                        fontWeight = FontWeight.Bold,
                        lineHeight = (10f / LocalDensity.current.fontScale).sp,
                    )
                }
            }
        }
        Text(
            "Tabs",
            style = MaterialTheme.typography.labelSmall,
            color = if (selected) Turu.Text else Turu.Muted,
            modifier = Modifier.padding(top = 2.dp),
        )
    }
}

/** A round avatar with two letters; for a tab, its status dot at the bottom right. */
@Composable
fun Avatar(label: String, size: Dp, tab: ShellTab? = null, tint: Color = Turu.Track) {
    Box(Modifier.size(size)) {
        Box(
            Modifier.fillMaxSize().clip(CircleShape).background(tint),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                initials(label),
                color = Turu.Text,
                fontWeight = FontWeight.SemiBold,
                // Sized to the circle, not the font scale: the circle doesn't grow with it.
                fontSize = (size.value * 0.36f / LocalDensity.current.fontScale).sp,
                maxLines = 1,
            )
        }
        if (tab != null) {
            val dot = Modifier
                .align(Alignment.BottomEnd)
                .size(size * 0.34f)
                .clip(CircleShape)
                .background(Turu.Panel)
                .padding(2.dp)
            if (tab.down != null || tab.game == "relogging") {
                // Starting or logging back in: a turning ring, not the idle tab's grey dot.
                CircularProgressIndicator(dot, strokeWidth = 1.5.dp, color = if (tab.down != null) Turu.Muted else Turu.Warning)
            } else {
                Box(dot.clip(CircleShape).background(statusColor(tab, dot = true)))
            }
        }
    }
}

/**
 * The panel beside the rail, over the dimmed game: the tabs, New tab and Accounts as pages pushed
 * in place. Back, or a tap on the scrim, closes what's on top.
 *
 * Opening slides it out from under the rail while the scrim fades in; closing reverses that. Both
 * run on [PanelMotion], the standard scheme, so nothing overshoots over the game. [onGone] says
 * when the closing slide is over, so the shell hides the view only then.
 */
@Composable
fun TabPanel(state: ShellState, actions: TabActions, onGone: () -> Unit = {}) {
    BackHandler(enabled = state.open) { state.back() }
    val motion = PanelMotion
    val shown = remember { MutableTransitionState(false) }
    shown.targetState = state.open
    LaunchedEffect(shown.isIdle, shown.currentState) { if (shown.isIdle && !shown.currentState) onGone() }
    // close() goes back to the Tabs page at once: the closing panel keeps the page it was on.
    var last by remember { mutableStateOf(state.page) }
    SideEffect { if (state.open) last = state.page }
    val page = if (state.open) state.page else last
    val currentPanelStart = if (state.tabs.tabs.isEmpty()) state.cutoutLeftDp.dp else 64.dp + state.cutoutLeftDp.dp
    var lastPanelStart by remember { mutableStateOf(currentPanelStart) }
    SideEffect { if (state.open) lastPanelStart = currentPanelStart }
    val panelStart = if (state.open) currentPanelStart else lastPanelStart
    CompositionLocalProvider(LocalProtocolTab provides (state.tabs.active == null || state.tabs.active?.mode == SlotMode.PROTOCOL)) {
    Box(Modifier.fillMaxSize()) {
        // The scrim: the game stays in view, dimmed; a tap closes the panel.
        AnimatedVisibility(
            visibleState = shown,
            // The rail stays in use beside the panel when tabs are open (it's drawn above this view).
            modifier = Modifier.padding(start = panelStart),
            enter = fadeIn(motion.defaultEffectsSpec()),
            exit = fadeOut(motion.fastEffectsSpec()),
            label = "scrim",
        ) {
            Box(
                Modifier
                    .fillMaxSize()
                    .background(Color.Black.copy(alpha = 0.48f))
                    .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null) {
                        state.close()
                    }
                    .semantics { contentDescription = "Close the panel" },
            )
        }
        AnimatedVisibility(
            visibleState = shown,
            modifier = Modifier.padding(start = panelStart),
            enter = slideInHorizontally(motion.defaultSpatialSpec()) { -it } + fadeIn(motion.defaultEffectsSpec()),
            exit = slideOutHorizontally(motion.fastSpatialSpec()) { -it } + fadeOut(motion.fastEffectsSpec()),
            label = "panel",
        ) {
            Surface(
                color = Turu.Panel,
                modifier = Modifier
                    .width(if (page in widePages || page is Page.CoreBotsRole || page is Page.ArmyPreset || page is Page.ArmyGear || page is Page.ArmyLogs || page is Page.CrashReport) 440.dp else PanelWidth)
                    .fillMaxHeight()
                    .border(width = 1.dp, color = Turu.Edge.copy(alpha = 0.6f))
                    // The window stays put under the keyboard (adjustNothing): the page shrinks above it.
                    .imePadding(),
            ) {
                // A new opening starts the pages afresh: no slide from the page the panel last closed on.
                // Pages slide on the standard scheme: no overshoot in a pane over the game.
                key(state.openings) {
                    AnimatedContent(
                        targetState = page,
                        transitionSpec = {
                            val forward = targetState !is Page.Tabs
                            val dir = if (forward) 1 else -1
                            (slideInHorizontally(motion.defaultSpatialSpec()) { it / 6 * dir } + fadeIn(motion.defaultEffectsSpec()))
                                .togetherWith(slideOutHorizontally(motion.fastSpatialSpec()) { -it / 8 * dir } + fadeOut(motion.fastEffectsSpec()))
                        },
                        label = "panel page",
                    ) { page ->
                        when (page) {
                            Page.Tabs -> TabsPage(state, actions)
                            Page.NewTab -> NewTabPage(state, actions)
                            Page.Accounts -> AccountsPage(state, actions.accounts, actions.select) { actions.window("accounts") }
                            Page.Scripts -> ScriptsPage(state, actions.scripts) { actions.window("script_loader") }
                            Page.Auto -> AutoPage(state, actions.scripts.models)
                            Page.Jump -> JumpPage(state, actions.scripts.models)
                            Page.Logs -> LogsPage(state, actions.scripts.models, actions.crashes) { actions.window("logs") }
                            is Page.CrashReport -> CrashReportPage(state, actions.crashes, page.name)
                            Page.More -> MorePage(state, actions.scripts.models, actions.window, actions.bank, actions.hideRail)
                            Page.Search -> SearchPage(state, actions.search) { actions.window("script_repo") }
                            Page.GameOptions -> GameOptionsPage(
                                state,
                                actions.gameOptions,
                                running = actions.scripts.models.scripts?.controls?.stop != null,
                            ) { actions.window("game_options") }
                            Page.AppOptions -> AppOptionsPage(state, actions.appOptions) { actions.window("application_options") }
                            Page.CoreBots -> CoreBotsPage(state, actions.coreBots) { actions.window("core_bots") }
                            is Page.CoreBotsRole -> CoreBotsRolePage(state, actions.coreBots, page.index) { actions.window("core_bots") }
                            Page.Scheduler -> SchedulerPage(state, actions.scheduler, openOptions = {}) { actions.window("scheduler") }
                            Page.Notifications -> NotificationsPage(state, actions.notifications) { actions.window("notifications") }
                        Page.Stats -> StatsPage(state, actions.stats) { actions.window("stats") }
                        Page.CurrentDrops -> DropsPage(state, actions.drops) { actions.window("current_drops") }
                        Page.Skills -> SkillsPage(state, actions.skills) { actions.window("skills") }
                        Page.Loadouts -> LoadoutsPage(state, actions.loadouts) { actions.window("loadouts") }
                        Page.FastTravel -> FastTravelPage(state, actions.fastTravel) { actions.window("fast_travel") }
                        Page.Butler -> ButlerPage(state, actions.butler) { actions.window("butler") }
                        Page.Cosmetics -> CosmeticsPage(state, actions.cosmetics) { actions.window("cosmetics") }
                        Page.DailyTracker -> DailyTrackerPage(state, actions.dailyTracker) { actions.window("daily_tracker") }
                        Page.Runtime -> RuntimePage(state, actions.runtime, notifyDrop = { state.push(Page.NotifyDrop) }) { actions.window("runtime") }
                        Page.NotifyDrop -> NotifyDropPage(state, actions.notifyDrop) { actions.window("notify_drop") }
                        Page.Update -> UpdatePage(state, actions.update) { actions.window("client_update") }
                        Page.Loader -> LoaderPage(state, actions.loader) { actions.window("loader") }
                        Page.Grabber -> GrabberPage(state, actions.grabber) { actions.window("grabber") }
                        Page.JunkItems -> JunkPage(state, actions.junk) { actions.window("junk_items") }
                        Page.Console -> ConsolePage(state, actions.console) { actions.window("console") }
                        Page.PacketLogger -> PacketLoggerPage(state, actions.packetLogger) { actions.window("packet_logger") }
                        Page.Spammer -> SpammerPage(state, actions.spammer) { actions.window("spammer") }
                        Page.Interceptor -> InterceptorPage(state, actions.interceptor) { actions.window("interceptor") }
                        Page.ScriptOptions -> ScriptOptionsPage(state, actions.scriptOptions) { actions.window("script_options") }
                        Page.Army -> ArmyPage(state, actions.army, actions.armyTravel, select = { id -> actions.select(id); state.close() }) { actions.window("army") }
                        Page.ArmyTravel -> ArmyTravelPage(state, actions.army, actions.armyTravel)
                            is Page.ArmyPreset -> ArmyPresetPage(state, actions.army, actions.armyTravel, page.editing, page.start)
                            is Page.ArmyGear -> ArmyGearPage(state, actions.armyClient, page.key, page.label)
                            is Page.ArmyLogs -> ArmyLogsPage(state, actions.armyClient, page.key, page.label) { actions.window("army") }
                            is Page.AccountForm -> AccountFormPage(state, actions.accounts, page.original)
                            Page.LaunchOptions -> LaunchOptionsPage(state, actions.accounts)
                            Page.Usage -> UsagePage(state, actions.usage, select = actions.select)
                        }
                    }
                }
            }
        }
    }
    }
}

/**
 * A native page's ⋮ with "Full window": the slot's egui window, which has what the page doesn't
 * (`adds`, said under it), opened in its picture with the panel out of the way.
 */
@Composable
fun FullWindowMenu(adds: String, open: () -> Unit, more: (@Composable (close: () -> Unit) -> Unit)? = null) {
    val protocol = LocalProtocolTab.current
    if (protocol && more == null) return
    var shown by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { shown = true }) { Icon(Icons.Rounded.MoreVert, contentDescription = "More", tint = Turu.Muted) }
        androidx.compose.material3.DropdownMenu(expanded = shown, onDismissRequest = { shown = false }, containerColor = Turu.Card) {
            more?.invoke { shown = false }
            if (!protocol) {
                androidx.compose.material3.DropdownMenuItem(
                    text = {
                        Column {
                            Text("Full window")
                            Text(adds, style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
                        }
                    },
                    onClick = { shown = false; open() },
                )
            }
        }
    }
}

/**
 * A page's top bar: a back arrow (or none on the first page), the title (with a line under it,
 * [subtitle], where a page has a state to keep in view), actions at the end.
 */
@Composable
fun PageBar(
    title: String,
    onBack: (() -> Unit)?,
    subtitle: String? = null,
    subtitleColor: Color = Turu.Muted,
    actions: @Composable () -> Unit = {},
) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (onBack != null) {
            IconButton(onClick = onBack) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back")
            }
        } else {
            Spacer(Modifier.width(12.dp))
        }
        Column(Modifier.weight(1f).padding(start = 4.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            subtitle?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = subtitleColor, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        actions()
    }
}

/** The status line under a tab's name: what it's doing, where, or why it isn't. */
private fun statusLine(tab: ShellTab): String {
    val where = tab.map?.let { " · $it" }.orEmpty()
    val mode = when {
        tab.mode == SlotMode.PROTOCOL -> " · No Flash"
        tab.mode == SlotMode.HEADLESS && tab.headlessMode -> " · Hidden Game"
        else -> ""
    }
    val base = when {
        tab.down != null -> "Starting…"
        tab.held != null -> "Closed for memory"
        tab.waits != null -> "Waiting for you: ${tab.waits}"
        tab.dropped -> "Disconnected"
        tab.game == "relogging" -> "Logging back in…"
        tab.game == "logged_out" -> when {
            tab.mode == SlotMode.PROTOCOL -> "Logged out"
            tab.account -> "Not logged in"
            else -> "At the login screen"
        }
        tab.busy -> (tab.script?.let { "Running $it" } ?: "Auto running") + where
        else -> tab.map?.let { "In $it" } ?: "In game"
    }
    return base + mode
}

/** The colour of a tab's state: its dot, and its status line where it needs you. */
private fun statusColor(tab: ShellTab, dot: Boolean): Color = when {
    tab.held != null -> Turu.Danger
    tab.waits != null -> Turu.Warning
    tab.dropped -> Turu.Danger
    tab.game == "relogging" -> Turu.Warning
    dot && tab.busy && tab.game == "in_game" -> Turu.Success
    else -> Turu.Muted
}

/** Closing it logs a character out: the panel asks first. */
private fun loggedIn(tab: ShellTab): Boolean =
    tab.down == null && (tab.busy || tab.game == "in_game" || tab.game == "relogging")

/** "Questwalker", "Questwalker and Hero", "Questwalker, Hero and Ash", "Questwalker, Hero, Ash and 2 more". */
private fun names(tabs: List<ShellTab>): String {
    val shown = tabs.take(3).map { it.label }
    val rest = tabs.size - shown.size
    return when {
        rest > 0 -> shown.joinToString(", ") + " and $rest more"
        shown.size > 1 -> shown.dropLast(1).joinToString(", ") + " and " + shown.last()
        else -> shown.firstOrNull().orEmpty()
    }
}

/** Close other tabs' question: whose scripts stop, and how many characters log out. */
private fun closeOthersText(others: List<ShellTab>): String {
    val loggedIn = others.filter(::loggedIn)
    val running = loggedIn.filter { it.busy }
    val out = if (loggedIn.size == 1) "them" else "${loggedIn.size} characters"
    return when {
        running.isEmpty() -> "${names(loggedIn)} ${if (loggedIn.size == 1) "is" else "are"} logged in. Closing will log $out out."
        running.size == 1 -> "A script is running on ${names(running)}. Closing will stop it and log $out out."
        else -> "Scripts are running on ${names(running)}. Closing will stop them and log $out out."
    }
}

/** It can log itself in from the panel: out of the game, not on its way back, with a saved login. */
private fun canLogIn(tab: ShellTab): Boolean =
    tab.down == null && tab.held == null && tab.account && tab.api != null && (tab.game == "dropped" || tab.game == "logged_out")

@Composable
private fun TabsPage(state: ShellState, actions: TabActions) {
    var closing by remember { mutableStateOf<ShellTab?>(null) }
    // Close other/all tabs ask first while any target tab is logged in: what they close is read
    // again on confirming, since tabs can come and go while the dialog is up.
    var closingOthers by remember { mutableStateOf(false) }
    var closingAll by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    // Tabs logging themselves in from here, and why one couldn't.
    var loggingIn by remember { mutableStateOf(emptySet<Int>()) }
    var loginErrors by remember { mutableStateOf(emptyMap<Int, String>()) }
    val tabs = state.tabs
    fun logIn(tab: ShellTab) {
        val api = tab.api ?: return
        val token = tab.token ?: return
        loggingIn = loggingIn + tab.id
        loginErrors = loginErrors - tab.id
        val client = ModelClient(api, token, models = emptyList(), logs = emptyList(), onView = { _, _ -> }, onLog = { _, _, _ -> })
        // A login waits for the server list and the world: up to a minute or so.
        client.call("/login", wait = 120_000) { error ->
            client.stop()
            loggingIn = loggingIn - tab.id
            if (error != null) loginErrors = loginErrors + (tab.id to error)
        }
    }
    val others = tabs.tabs.filter { it.id != tabs.shown }
    fun closeOthers() = others.forEach { actions.close(it.id) }
    fun closeAll() {
        // Close background tabs first so closing the shown tab doesn't briefly hand over to one about to close.
        tabs.tabs.filter { it.id != tabs.shown }.forEach { actions.close(it.id) }
        tabs.tabs.firstOrNull { it.id == tabs.shown }?.let { actions.close(it.id) }
    }
    LaunchedEffect(tabs.ruffleFull, tabs.full) {
        if (tabs.ruffleFull && !tabs.full && !actions.accounts.loaded) {
            actions.accounts.reload()
        }
    }
    Column(Modifier.fillMaxSize()) {
        PageBar("Tabs", onBack = null) {
            val countCap = if (tabs.hasProtocol) tabs.most else tabs.ruffleCap
            Text(
                "${tabs.tabs.size} of $countCap",
                style = MaterialTheme.typography.labelMedium,
                color = Turu.Muted,
                modifier = Modifier.padding(end = if (others.isEmpty()) 16.dp else 0.dp),
            )
            // With one tab the row already has ✕; with two or more, offer bulk close actions.
            if (others.isNotEmpty()) {
                Box {
                    IconButton(onClick = { menu = true }) {
                        Icon(Icons.Rounded.MoreVert, contentDescription = "More for tabs", tint = Turu.Muted)
                    }
                    androidx.compose.material3.DropdownMenu(
                        expanded = menu,
                        onDismissRequest = { menu = false },
                        containerColor = Turu.Card,
                    ) {
                        androidx.compose.material3.DropdownMenuItem(
                            text = { Text("Close other tabs", color = Turu.Danger) },
                            onClick = {
                                menu = false
                                if (others.any(::loggedIn)) closingOthers = true else closeOthers()
                            },
                        )
                        androidx.compose.material3.DropdownMenuItem(
                            text = { Text("Close all tabs", color = Turu.Danger) },
                            onClick = {
                                menu = false
                                if (tabs.tabs.any(::loggedIn)) closingAll = true else closeAll()
                            },
                        )
                    }
                }
            }
        }
        LazyColumn(Modifier.weight(1f)) {
            items(tabs.tabs, key = { it.id }) { tab ->
                val selected = tab.id == tabs.shown
                ListItem(
                    modifier = Modifier
                        .padding(horizontal = 8.dp, vertical = 2.dp)
                        .clip(MaterialTheme.shapes.medium)
                        .then(if (selected) Modifier.semantics { stateDescription = "On screen" } else Modifier)
                        .selectable(selected = selected, onClick = {
                            actions.select(tab.id)
                            state.close()
                        }),
                    colors = ListItemDefaults.colors(
                        containerColor = selectionTint(selected),
                    ),
                    leadingContent = { Avatar(tab.label, size = 40.dp, tab = tab) },
                    supportingContent = {
                        Column {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                if (tab.down != null || tab.game == "relogging") {
                                    CircularProgressIndicator(Modifier.size(12.dp), strokeWidth = 1.5.dp, color = statusColor(tab, dot = false))
                                    Spacer(Modifier.width(6.dp))
                                }
                                Text(
                                    statusLine(tab),
                                    color = statusColor(tab, dot = false),
                                    // A held tab's isn't cut short at large font scales: it says why.
                                    maxLines = if (tab.held != null) 2 else 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            loginErrors[tab.id]?.takeIf { canLogIn(tab) }?.let { error ->
                                Text(
                                    "Couldn't log in: $error",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = Turu.Danger,
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.padding(top = 2.dp),
                                )
                            }
                            // Held after kills for memory: why, and Start again (which logs it in
                            // and starts its script, as its restart would have).
                            if (tab.down == null && tab.held != null) {
                                Text(
                                    tab.held,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = Turu.Muted,
                                    modifier = Modifier.padding(top = 2.dp),
                                )
                                TextButton(
                                    onClick = { actions.startAgain(tab.id) },
                                    contentPadding = PaddingValues(horizontal = 0.dp),
                                ) { Text("Start again") }
                            }
                            if (canLogIn(tab)) {
                                if (tab.id in loggingIn) {
                                    Row(Modifier.height(40.dp), verticalAlignment = Alignment.CenterVertically) {
                                        CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 1.5.dp)
                                        Spacer(Modifier.width(8.dp))
                                        Text("Logging in…", style = MaterialTheme.typography.labelLarge, color = Turu.Muted)
                                    }
                                } else {
                                    TextButton(
                                        onClick = { logIn(tab) },
                                        contentPadding = PaddingValues(horizontal = 0.dp),
                                    ) { Text(if (tab.dropped) "Log in again" else "Log in") }
                                }
                            }
                        }
                    },
                    trailingContent = {
                        IconButton(onClick = { if (loggedIn(tab)) closing = tab else actions.close(tab.id) }) {
                            Icon(Icons.Rounded.Close, contentDescription = "Close ${tab.label}'s tab", tint = Turu.Muted)
                        }
                    },
                ) { Text(tab.label, maxLines = 1, overflow = TextOverflow.Ellipsis) }
            }
        }
        HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f))
        // What the tabs take of the phone: whether another fits; Usage has the detail.
        UsageLine(actions.usage) { state.push(Page.Usage) }
        val launchMode = actions.accounts.list.mode
        val blockedByRuffleLimit = !tabs.full && tabs.ruffleFull && actions.accounts.loaded && launchMode != SlotMode.PROTOCOL
        if (blockedByRuffleLimit) {
            Text(
                tabs.ruffleFullNotice,
                style = MaterialTheme.typography.bodyMedium,
                color = Turu.Muted,
                modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp),
            )
        }
        Row(
            Modifier.fillMaxWidth().padding(12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (blockedByRuffleLimit && tabs.raisable) {
                // Ruffle Tab Limit's tabs: raising it is the way on (Options asks first above 4).
                OutlinedButton(
                    onClick = { state.raiseTabLimit() },
                    modifier = Modifier.weight(1f).height(48.dp),
                ) { Text("Raise Tab Limit", maxLines = 1) }
            } else if (tabs.full) {
                Text(
                    "Close a tab to open another",
                    style = MaterialTheme.typography.bodyMedium,
                    color = Turu.Muted,
                    modifier = Modifier.weight(1f).padding(start = 4.dp),
                )
            } else {
                FilledTonalButton(
                    onClick = {
                        actions.accounts.reload()
                        state.push(Page.NewTab)
                    },
                    modifier = Modifier.weight(1f).height(48.dp),
                ) {
                    Icon(Icons.Rounded.Add, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text("New tab")
                }
            }
            Spacer(Modifier.width(8.dp))
            TextButton(
                onClick = {
                    actions.accounts.reload()
                    state.push(Page.Accounts)
                },
                modifier = Modifier.height(48.dp),
            ) { Text("Accounts") }
        }
    }
    closing?.let { tab ->
        AlertDialog(
            onDismissRequest = { closing = null },
            title = { Text("Close ${tab.label}'s tab?") },
            text = {
                Text(
                    if (tab.busy) {
                        "A script is running on this tab. Closing it will stop the script and log ${tab.label} out."
                    } else {
                        "${tab.label} is logged in. Closing this tab will log them out."
                    },
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    actions.close(tab.id)
                    closing = null
                }) { Text("Close tab", color = Turu.Danger) }
            },
            dismissButton = { TextButton(onClick = { closing = null }) { Text("Cancel") } },
            containerColor = Turu.Card,
        )
    }
    // The other tabs closed themselves meanwhile: nothing left to ask about.
    LaunchedEffect(others.isEmpty()) { if (others.isEmpty()) closingOthers = false }
    if (closingOthers) {
        if (others.isNotEmpty()) {
            val count = if (others.size == 1) "1 other tab" else "${others.size} other tabs"
            AlertDialog(
                onDismissRequest = { closingOthers = false },
                title = { Text("Close $count?") },
                text = {
                    Text(
                        if (others.any(::loggedIn)) {
                            closeOthersText(others)
                        } else {
                            "None of them is logged in any more."
                        },
                    )
                },
                confirmButton = {
                    TextButton(onClick = {
                        closingOthers = false
                        closeOthers()
                    }) { Text(if (others.size == 1) "Close 1 tab" else "Close ${others.size} tabs", color = Turu.Danger) }
                },
                dismissButton = { TextButton(onClick = { closingOthers = false }) { Text("Cancel") } },
                containerColor = Turu.Card,
            )
        }
    }
    // All tabs closed themselves meanwhile: nothing left to ask about.
    LaunchedEffect(tabs.tabs.isEmpty()) { if (tabs.tabs.isEmpty()) closingAll = false }
    if (closingAll) {
        if (tabs.tabs.isNotEmpty()) {
            val all = tabs.tabs
            AlertDialog(
                onDismissRequest = { closingAll = false },
                title = { Text(if (all.size == 1) "Close 1 tab?" else "Close all ${all.size} tabs?") },
                text = {
                    Text(
                        if (all.any(::loggedIn)) {
                            closeOthersText(all)
                        } else {
                            "None of them is logged in any more."
                        },
                    )
                },
                confirmButton = {
                    TextButton(onClick = {
                        closingAll = false
                        closeAll()
                    }) { Text(if (all.size == 1) "Close 1 tab" else "Close ${all.size} tabs", color = Turu.Danger) }
                },
                dismissButton = { TextButton(onClick = { closingAll = false }) { Text("Cancel") } },
                containerColor = Turu.Card,
            )
        }
    }
}

/**
 * New tab: an account to start in it (those already in a tab last, to switch to), or a blank tab
 * at the game's login screen, kept at the foot.
 */
@Composable
private fun NewTabPage(state: ShellState, actions: TabActions) {
    val accounts = actions.accounts
    // Stable: the saved order within each group.
    val listed = accounts.list.accounts.sortedBy { it.tab != null }
    Column(Modifier.fillMaxSize()) {
        PageBar("New tab", onBack = { state.back() }) {
            TextButton(onClick = { state.push(Page.Accounts) }) { Text("Accounts") }
        }
        LazyColumn(Modifier.weight(1f)) {
            if (state.tabs.full) {
                item {
                    Text(
                        "All ${state.tabs.most} tabs are in use. Close a tab to open another.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = Turu.Muted,
                        modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
                    )
                }
            }
            if (accounts.loaded && accounts.list.mode != SlotMode.PROTOCOL && !state.tabs.full && state.tabs.ruffleFull) {
                item {
                    Text(
                        state.tabs.ruffleFullNotice,
                        style = MaterialTheme.typography.bodyMedium,
                        color = Turu.Muted,
                        modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
                    )
                }
            }
            if (accounts.loaded && listed.isEmpty()) {
                item {
                    Text(
                        if (state.tabs.ruffleFull) {
                            "No saved accounts yet. Add one in Accounts."
                        } else {
                            "No saved accounts yet. Add one in Accounts, or open a blank tab to log in manually."
                        },
                        style = MaterialTheme.typography.bodyMedium,
                        color = Turu.Muted,
                        modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
                    )
                }
            }
            items(listed, key = { it.username }) { account ->
                val canStart = state.tabs.freeFor(accounts.list.mode) > 0
                val canRaise = !canStart && accounts.list.mode != SlotMode.PROTOCOL && state.tabs.raisable
                AccountRow(
                    account = account,
                    starting = account.username in accounts.starting,
                    onStart = {
                        if (canStart) {
                            accounts.start(account)
                            state.close()
                        } else if (canRaise) {
                            state.raiseTabLimit()
                        }
                    },
                    onShow = { tab ->
                        actions.select(tab)
                        state.close()
                    },
                    shown = state.tabs.shown,
                    tabMode = account.tab?.let { id -> state.tabs.tabs.firstOrNull { it.id == id }?.mode },
                    canStart = canStart || canRaise,
                )
            }
        }
        HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f))
        val blankBlocked = state.tabs.ruffleFull
        val blankCanRaise = blankBlocked && state.tabs.raisable
        ListItem(
            modifier = Modifier
                .padding(horizontal = 8.dp, vertical = 4.dp)
                .clip(MaterialTheme.shapes.medium)
                .clickable(enabled = !blankBlocked || blankCanRaise) {
                    if (blankCanRaise) {
                        state.raiseTabLimit()
                    } else {
                        actions.blank()
                        state.close()
                    }
                },
            colors = ListItemDefaults.colors(containerColor = Color.Transparent),
            leadingContent = {
                Box(
                    Modifier.size(40.dp).clip(CircleShape).background(Turu.Card),
                    contentAlignment = Alignment.Center,
                ) { Icon(Icons.Rounded.Person, contentDescription = null, tint = Turu.Muted) }
            },
            supportingContent = {
                Text(
                    when {
                        blankCanRaise -> "Ruffle Tab Limit (${state.tabs.limit}) reached. Tap to raise."
                        state.tabs.ruffleAtMost -> "Close a Ruffle tab to open another"
                        blankBlocked -> "Close a tab to open another"
                        else -> "Log in manually"
                    },
                    color = Turu.Muted,
                )
            },
        ) { Text("Blank tab", color = if (blankBlocked) Turu.Muted else Turu.Text) }
    }
}
