package com.muktiarafi.turu

import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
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
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material3.Button
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewCompositionStrategy
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.muktiarafi.turu.models.Api
import com.muktiarafi.turu.models.BankAct
import com.muktiarafi.turu.models.CoolingLevel
import com.muktiarafi.turu.models.CoolingNoticeView
import com.muktiarafi.turu.models.GameOptionsAct
import com.muktiarafi.turu.models.NativeTabs
import com.muktiarafi.turu.models.OptionValue
import com.muktiarafi.turu.models.SlotMessage
import com.muktiarafi.turu.models.SlotMode
import com.muktiarafi.turu.models.TabRequest

/**
 * The shell's own screens, in Compose over the slot's `SurfaceView` (docs/NATIVE_UI_PROPOSAL.md,
 * L5a and L5b; docs/UI.md, "Native shells", Android): the native rail down the left (the Tabs
 * item, the rail's items, the script chip and run controls), and the panel its items open beside
 * it (the tabs, New tab, Accounts, the Script Loader, Auto, Jump, Logs, More). The slots draw no
 * rail and keep its room (`ToClient::Tabs`' `native_rail`). Three views: the rail, or while it's
 * hidden the `›` handle; the panel, only while open, under the rail so the rail stays in use.
 * Touches elsewhere go to the slot on screen ([hits]).
 */
class ShellScreens(private val activity: TuruActivity) {
    val state = ShellState()

    /** Turu's memory and CPU, for the Tabs page's line and Usage (read while the activity lives). */
    val usage = UsageMonitor(activity, askSlots = { activity.shell?.askUsage() }, askHour = { activity.shell?.askUsageHour() }).also { it.start() }

    /** Stops background workers owned by the shell's screens when the activity is destroyed. */
    fun stop() {
        usage.stop()
        actions.accounts.stop()
    }

    /** The tab on screen's view models, read for the rail and its pages. */
    private val models = TabModels()

    private val scripts = ScriptsPanel(models) { window -> openWindow(window) }.also {
        it.openSearch = { state.push(Page.Search) }
        it.openOptions = { state.push(Page.ScriptOptions) }
    }

    /** The shell's tab actions, as if from the slot on screen (`SlotShell.asShown`). */
    private val actions = TabActions(
        select = { id -> activity.shell?.asShown(TabRequest.select_tab(id.toUInt())) },
        close = { id -> activity.shell?.asShown(TabRequest.close_tab(id.toUInt())) },
        startAgain = { id -> activity.shell?.toSlot(id, SlotMessage.start_again) },
        blank = { activity.shell?.asShown(TabRequest.open_tab) },
        usage = usage,
        accounts = AccountsPanel { actions -> activity.shell?.actions(actions) },
        scripts = scripts,
        window = ::openWindow,
        hideRail = { railHidden(true) },
        bank = {
            close()
            models.act(Api.bank, BankAct.OPEN)
        },
        search = SearchPanel(),
        gameOptions = GameOptionsPanel(),
        appOptions = AppOptionsPanel(),
        coreBots = CoreBotsPanel(),
        scheduler = SchedulerPanel(),
        crashes = CrashesPanel(),
        army = ArmyPanel(),
        notifications = NotificationsPanel(),
        stats = StatsPanel(),
        drops = DropsPanel(),
        skills = SkillsPanel(),
        loadouts = LoadoutsPanel(),
        fastTravel = FastTravelPanel(),
        butler = ButlerPanel(),
        cosmetics = CosmeticsPanel(),
        dailyTracker = DailyTrackerPanel(),
        runtime = RuntimePanel(),
        notifyDrop = NotifyDropPanel(),
        update = UpdatePanel(),
        loader = LoaderPanel(),
        grabber = GrabberPanel(),
        junk = JunkPanel(),
        console = ConsolePanel(),
        scriptOptions = ScriptOptionsPanel(),
        armyTravel = ArmyTravelPanel(),
        armyClient = ArmyClientPanel(),
        packetLogger = packetLoggerPanel(),
        spammer = spammerPanel(),
        interceptor = interceptorPanel(),
    )

    private val railActions = RailActions(
        open = { page -> if (state.open && state.page == page) close() else open(page) },
        bank = { models.act(Api.bank, BankAct.OPEN) },
        window = ::openWindow,
        scripts = scripts,
    )

    private val rail = ComposeView(activity).apply {
        isFocusable = false
        setViewCompositionStrategy(ViewCompositionStrategy.DisposeOnDetachedFromWindow)
        setContent {
            ShellTheme {
                NativeRail(state, models, railActions) { if (state.open && state.page == Page.Tabs) close() else open(Page.Tabs) }
                BankNote(models)
            }
        }
    }

    private val handle = ComposeView(activity).apply {
        isFocusable = false
        visibility = View.GONE
        setViewCompositionStrategy(ViewCompositionStrategy.DisposeOnDetachedFromWindow)
        setContent { ShellTheme { RailHandle(state.cutoutLeftDp.let { androidx.compose.ui.unit.Dp(it) }) { railHidden(false) } } }
    }

    private val headlessCover = ComposeView(activity).apply {
        isFocusable = false
        visibility = View.GONE
        setViewCompositionStrategy(ViewCompositionStrategy.DisposeOnDetachedFromWindow)
        setContent {
            ShellTheme {
                var loggingIn by remember { mutableStateOf(emptySet<Int>()) }
                var loginErrors by remember { mutableStateOf(emptyMap<Int, String>()) }
                val active = state.tabs.active
                val activeId = active?.id
                val activeApi = active?.api
                val activeGame = active?.game
                LaunchedEffect(activeId, activeApi, activeGame) {
                    if (activeId != null && (activeGame == "in_game" || activeGame == "relogging")) {
                        loggingIn = loggingIn - activeId
                        if (activeGame == "in_game") {
                            loginErrors = loginErrors - activeId
                        }
                    }
                }
                DisposableEffect(activeId, activeApi) {
                    onDispose {
                        if (activeId != null) {
                            loggingIn = loggingIn - activeId
                        }
                    }
                }
                if (active != null && active.headlessMode) {
                    val railOffset = if (state.tabs.railHidden) state.cutoutLeftDp.dp else (state.cutoutLeftDp + 64f).dp
                    HeadlessCover(
                        tab = active,
                        loggingIn = active.id in loggingIn,
                        loginError = loginErrors[active.id],
                        lastLog = models.scriptLog.lastOrNull()?.second,
                        startPadding = railOffset,
                        onLogIn = {
                            val tabId = active.id
                            loggingIn = loggingIn + tabId
                            loginErrors = loginErrors - tabId
                            models.call("/login", wait = 120_000) { error ->
                                loggingIn = loggingIn - tabId
                                if (error != null) loginErrors = loginErrors + (tabId to error)
                            }
                        },
                        onScripts = { open(Page.Scripts) },
                        onLogs = { open(Page.Logs) },
                        onShowGame = {
                            models.act(Api.gameOptions, GameOptionsAct.set("Headless Mode", OptionValue.switch(false)))
                        },
                    )
                }
            }
        }
    }

    private val emptyShell = ComposeView(activity).apply {
        isFocusable = false
        visibility = View.GONE
        setViewCompositionStrategy(ViewCompositionStrategy.DisposeOnDetachedFromWindow)
        setContent {
            ShellTheme {
                EmptyShell(
                    accounts = actions.accounts,
                    cutoutLeftDp = state.cutoutLeftDp,
                    onAccounts = { open(Page.Accounts) },
                    onAddAccount = {
                        open(Page.Accounts)
                        state.push(Page.AccountForm(null))
                    },
                    onEditAccount = { account ->
                        open(Page.Accounts)
                        state.push(Page.AccountForm(account))
                    },
                    onLaunchOptions = { open(Page.LaunchOptions) },
                    onBlank = { actions.blank() },
                )
            }
        }
    }

    private val panel = ComposeView(activity).apply {
        visibility = View.GONE
        setViewCompositionStrategy(ViewCompositionStrategy.DisposeOnDetachedFromWindow)
        // Hidden only once the closing slide is over (and the panel wasn't opened again meanwhile).
        setContent { ShellTheme { TabPanel(state, actions) { if (!state.open) visibility = View.GONE } } }
    }

    private val prompts = PromptsPanel()

    /** The prompts' own view: always attached and visible, drawing nothing but their dialog. */
    private val promptsView = ComposeView(activity).apply {
        isFocusable = false
        setViewCompositionStrategy(ViewCompositionStrategy.DisposeOnDetachedFromWindow)
        setContent { ShellTheme { PromptsHost(state, prompts, models, window = ::openWindow, open = ::openScreen, report = ::openCrash) } }
    }

    init {
        state.onOpenChanged = { open ->
            // Closing leaves the view up for the panel's slide; TabPanel hides it when that's done.
            if (open) panel.visibility = View.VISIBLE
            // The keys go back to the slot (egui's text boxes, the game) once the panel is gone.
            if (!open) activity.focusSurface()
        }
    }

    fun attach(parent: ViewGroup) {
        val wrap = ViewGroup.LayoutParams.WRAP_CONTENT
        val full = ViewGroup.LayoutParams.MATCH_PARENT
        parent.addView(headlessCover, FrameLayout.LayoutParams(full, full))
        parent.addView(emptyShell, FrameLayout.LayoutParams(full, full))
        parent.addView(panel, FrameLayout.LayoutParams(full, full))
        parent.addView(rail, FrameLayout.LayoutParams(wrap, full))
        parent.addView(handle, FrameLayout.LayoutParams(wrap, wrap, Gravity.START or Gravity.CENTER_VERTICAL))
        parent.addView(promptsView, FrameLayout.LayoutParams(0, 0))
        updateRail()
    }

    /** The shell's tab list (`slots::NativeTabs`), on the main thread. */
    fun tabs(tabs: NativeTabs) {
        val wasEmpty = state.tabs.tabs.isEmpty()
        state.tabs = ShellTabs.from(tabs)
        usage.tabs(state.tabs.tabs)
        models.follow(state.tabs.active)
        updateRail()
        // A tab opened or closed: where each account plays changed (and the empty shell lists them).
        if (state.open || state.tabs.tabs.isEmpty() || wasEmpty) actions.accounts.reload()
    }

    /**
     * Why the tab on screen draws more lightly (`ShellAction.cooling`: the phone's heat, Battery
     * Saver), for Usage; its notice as cooling begins, and taken away once it no longer holds.
     */
    fun cooling(level: CoolingLevel, batterySaver: Boolean, notice: CoolingNoticeView?, withdraw: Boolean) {
        usage.cooling = Cooling(level, batterySaver)
        if (notice != null) {
            state.coolingNotice = notice
        } else if (withdraw) {
            state.coolingNotice = null
        }
    }

    /** No tab draws: nothing is lighter, and a notice still up goes. */
    fun noCooling() {
        usage.cooling = Cooling(CoolingLevel.NONE, false)
        state.coolingNotice = null
    }

    /** A window the shell has natively, opened in a slot's egui menus (`ToShell::OpenScreen`). */
    fun openScreen(screen: String) {
        when (screen) {
            "accounts" -> open(Page.Accounts)
            "scripts" -> open(Page.Scripts)
            "search" -> open(Page.Search)
            "game_options" -> open(Page.GameOptions)
            "app_options" -> open(Page.AppOptions)
            "core_bots" -> open(Page.CoreBots)
            "scheduler" -> open(Page.Scheduler)
            "army" -> open(Page.Army)
            "notifications" -> open(Page.Notifications)
            "stats" -> open(Page.Stats)
            "current_drops" -> open(Page.CurrentDrops)
            "skills" -> open(Page.Skills)
            "loadouts" -> open(Page.Loadouts)
            "fast_travel" -> open(Page.FastTravel)
            "butler" -> open(Page.Butler)
            "cosmetics" -> open(Page.Cosmetics)
            "daily_tracker" -> open(Page.DailyTracker)
            "runtime" -> open(Page.Runtime)
            "notify_drop" -> open(Page.NotifyDrop)
            "client_update" -> open(Page.Update)
            "loader" -> open(Page.Loader)
            "grabber" -> open(Page.Grabber)
            "junk_items" -> open(Page.JunkItems)
            "console" -> open(Page.Console)
            "packet_logger" -> open(Page.PacketLogger)
            "spammer" -> open(Page.Spammer)
            "interceptor" -> open(Page.Interceptor)
            "script_options" -> open(Page.ScriptOptions)
            "logs" -> open(Page.Logs)
            "crashes" -> {
                state.logsKind = "crashes"
                open(Page.Logs)
            }
        }
    }

    /** Logs > Crashes on the report `name` (the crash notice's Show report); Back goes to the list. */
    fun openCrash(name: String) {
        state.logsKind = "crashes"
        open(Page.Logs)
        state.push(Page.CrashReport(name))
    }

    fun open(page: Page) {
        if (page == Page.Accounts || page == Page.NewTab) actions.accounts.reload()
        state.openAt(page)
    }

    fun close() = state.close()

    /** One of the slot on screen's egui windows (`Windows::open`'s key), the panel out of its way. */
    private fun openWindow(window: String) {
        val active = state.tabs.active
        if (active?.mode == SlotMode.PROTOCOL) return
        if (active?.headlessMode == true) {
            models.act(Api.gameOptions, GameOptionsAct.set("Headless Mode", OptionValue.switch(false)))
        }
        activity.shell?.toShown(SlotMessage.open_window(window))
        close()
    }

    /** Hides or shows the rail in every tab: each gives the game the room and keeps the choice. */
    private fun railHidden(hidden: Boolean) {
        if (hidden) close()
        activity.shell?.toAll(SlotMessage.rail_hidden(hidden))
    }

    /** The display cutout on the left, in window pixels: the rail and panel keep clear of it. */
    fun cutout(left: Int) {
        state.cutoutLeftDp = left / activity.resources.displayMetrics.density
    }

    /** The rail hides with the tab on screen's choice (`side_bar_hidden`), its handle showing. */
    private fun updateRail() {
        val noTabs = state.tabs.tabs.isEmpty()
        val hidden = state.tabs.railHidden
        rail.visibility = if (hidden || noTabs) View.GONE else View.VISIBLE
        handle.visibility = if (hidden && !noTabs) View.VISIBLE else View.GONE
        headlessCover.visibility = if (state.tabs.active?.headlessMode == true) View.VISIBLE else View.GONE
        emptyShell.visibility = if (noTabs) View.VISIBLE else View.GONE
        if (hidden && state.open) state.close()
    }

    /** Whether a finger down at window (`x`, `y`) lands on a native screen, not the slot's. */
    fun hits(x: Float, y: Float): Boolean {
        if (panel.visibility == View.VISIBLE || headlessCover.visibility == View.VISIBLE || emptyShell.visibility == View.VISIBLE) {
            return true
        }
        return listOf<View>(rail, handle).any { view ->
            if (view.visibility != View.VISIBLE) return@any false
            val at = IntArray(2)
            view.getLocationInWindow(at)
            x >= at[0] && y >= at[1] && x < at[0] + view.width && y < at[1] + view.height
        }
    }
}

/**
 * Native headless viewport cover shown behind the rail and panel for Protocol (Flashless) slots
 * and Ruffle headless slots. Surfaces cached live status and contextual check-in controls while
 * keeping tool pages primary and absorbing touches over the suspended stage.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun HeadlessCover(
    tab: ShellTab,
    loggingIn: Boolean,
    loginError: String?,
    lastLog: String?,
    startPadding: androidx.compose.ui.unit.Dp,
    onLogIn: () -> Unit,
    onScripts: () -> Unit,
    onLogs: () -> Unit,
    onShowGame: () -> Unit,
) {
    val protocol = tab.mode == SlotMode.PROTOCOL
    val statusText = headlessStatusText(tab)
    val statusColor = headlessStatusColor(tab)
    val canLogIn = tab.down == null &&
        tab.held == null &&
        tab.account &&
        tab.api != null &&
        (tab.game == "dropped" || tab.game == "logged_out")
    val detailText = if (canLogIn && !loginError.isNullOrEmpty()) loginError else lastLog?.trim()?.takeIf { it.isNotEmpty() }
    val detailIsError = canLogIn && !loginError.isNullOrEmpty()
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Turu.Inset)
            .padding(start = startPadding + 24.dp, end = 24.dp, top = 24.dp, bottom = 24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            modifier = Modifier
                .widthIn(max = 360.dp)
                .verticalScroll(rememberScrollState()),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            Icon(
                imageVector = if (protocol) RailIcons.Protocol else RailIcons.MonitorOff,
                contentDescription = null,
                tint = Turu.Muted,
                modifier = Modifier.size(32.dp),
            )
            Spacer(Modifier.height(10.dp))
            Text(
                text = tab.label.ifEmpty { if (protocol) "Headless Lite" else "Headless Mode" },
                style = MaterialTheme.typography.titleMedium,
                color = Turu.Text,
                textAlign = TextAlign.Center,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Spacer(Modifier.height(6.dp))
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.Center,
            ) {
                Box(
                    Modifier
                        .size(8.dp)
                        .clip(CircleShape)
                        .background(statusColor),
                )
                Spacer(Modifier.width(8.dp))
                Text(
                    text = statusText,
                    style = MaterialTheme.typography.bodyMedium,
                    color = if (statusColor == Turu.Danger || statusColor == Turu.Warning) statusColor else Turu.Muted,
                    textAlign = TextAlign.Center,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Spacer(Modifier.height(8.dp))
            Box(
                modifier = Modifier
                    .clip(CircleShape)
                    .background(Turu.Card)
                    .border(1.dp, Turu.Edge, CircleShape)
                    .padding(horizontal = 10.dp, vertical = 4.dp),
            ) {
                Text(
                    text = if (protocol) "Headless · Lite" else "Headless · Standard",
                    style = MaterialTheme.typography.labelMedium,
                    color = Turu.Muted,
                )
            }
            if (!detailText.isNullOrEmpty()) {
                Spacer(Modifier.height(8.dp))
                Text(
                    text = detailText,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (detailIsError) Turu.Danger else Turu.Muted,
                    textAlign = TextAlign.Center,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Spacer(Modifier.height(16.dp))
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (canLogIn) {
                    Button(
                        onClick = onLogIn,
                        enabled = !loggingIn,
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) {
                        Text(if (loggingIn) "Logging in…" else "Log in")
                    }
                }
                OutlinedButton(
                    onClick = onScripts,
                    modifier = Modifier.heightIn(min = 48.dp),
                ) {
                    Text("Scripts")
                }
                OutlinedButton(
                    onClick = onLogs,
                    modifier = Modifier.heightIn(min = 48.dp),
                ) {
                    Text("Logs")
                }
                if (!protocol) {
                    OutlinedButton(
                        onClick = onShowGame,
                        enabled = tab.api != null,
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) {
                        Text("Show game")
                    }
                }
            }
        }
    }
}

private fun headlessStatusText(tab: ShellTab): String {
    val where = tab.map?.let { " · $it" }.orEmpty()
    return when {
        tab.down != null -> "Starting…"
        tab.held != null -> "Closed for memory"
        tab.waits != null -> "Waiting for you: ${tab.waits}"
        tab.dropped -> "Disconnected"
        tab.game == "relogging" -> "Logging in…"
        tab.game == "logged_out" -> when {
            tab.mode == SlotMode.PROTOCOL -> "Logged out"
            tab.account -> "Not logged in"
            else -> "At the login screen"
        }
        tab.busy -> (tab.script?.let { "Running $it" } ?: "Auto running") + where
        else -> tab.map?.let { "Idle in $it" } ?: "Idle"
    }
}

private fun headlessStatusColor(tab: ShellTab): Color = when {
    tab.held != null || tab.dropped -> Turu.Danger
    tab.waits != null || tab.game == "relogging" -> Turu.Warning
    tab.busy && tab.game == "in_game" -> Turu.Success
    else -> Turu.Muted
}

/**
 * Full-viewport launcher shown when 0 tabs are running: keeps the rail hidden, surfaces the
 * current launch mode and saved accounts for 1-tap start, and pins Blank tab at the foot.
 */
@Composable
private fun EmptyShell(
    accounts: AccountsPanel,
    cutoutLeftDp: Float,
    onAccounts: () -> Unit,
    onAddAccount: () -> Unit,
    onEditAccount: (Account) -> Unit,
    onLaunchOptions: () -> Unit,
    onBlank: () -> Unit,
) {
    LaunchedEffect(Unit) { accounts.reload() }
    val list = accounts.list
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Turu.Inset)
            .padding(
                start = (cutoutLeftDp + 16f).dp,
                end = 16.dp,
                top = 12.dp,
                bottom = 12.dp,
            ),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            color = Turu.Panel,
            shape = MaterialTheme.shapes.large,
            modifier = Modifier
                .widthIn(max = 480.dp)
                .fillMaxSize()
                .border(1.dp, Turu.Edge.copy(alpha = 0.6f), MaterialTheme.shapes.large),
        ) {
            Column(Modifier.fillMaxSize()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 56.dp)
                        .padding(start = 16.dp, end = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "No tabs open",
                        style = MaterialTheme.typography.titleMedium,
                        color = Turu.Text,
                        modifier = Modifier.weight(1f),
                    )
                    TextButton(
                        onClick = onAccounts,
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) {
                        Text("Accounts")
                    }
                }
                LaunchRow(list, onLaunchOptions)
                HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f))
                LazyColumn(Modifier.weight(1f)) {
                    if (accounts.loaded && list.accounts.isEmpty()) {
                        item(key = "empty") {
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 20.dp, vertical = 16.dp),
                                verticalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Text(
                                    text = "Add an account to start with one tap, or open a blank tab to log in manually.",
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = Turu.Muted,
                                )
                                FilledTonalButton(
                                    onClick = onAddAccount,
                                    modifier = Modifier.heightIn(min = 48.dp),
                                ) {
                                    Icon(Icons.Rounded.Add, contentDescription = null, modifier = Modifier.size(18.dp))
                                    Spacer(Modifier.width(8.dp))
                                    Text("Add account")
                                }
                            }
                        }
                    }
                    items(list.accounts, key = { it.username }) { account ->
                        AccountRow(
                            account = account,
                            starting = account.username in accounts.starting,
                            onStart = { accounts.start(account) },
                            onShow = {},
                            shown = null,
                            tabMode = null,
                            failed = accounts.failed[account.username],
                            onAddPassword = { onEditAccount(account) }.takeIf { list.keepsPasswords },
                        )
                    }
                }
                HorizontalDivider(color = Turu.Edge.copy(alpha = 0.5f))
                ListItem(
                    modifier = Modifier
                        .padding(horizontal = 8.dp, vertical = 4.dp)
                        .clip(MaterialTheme.shapes.medium)
                        .clickable(onClick = onBlank),
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    leadingContent = {
                        Box(
                            Modifier
                                .size(40.dp)
                                .clip(CircleShape)
                                .background(Turu.Card),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(Icons.Rounded.Person, contentDescription = null, tint = Turu.Muted)
                        }
                    },
                    supportingContent = { Text("Log in manually", color = Turu.Muted) },
                ) {
                    Text("Blank tab")
                }
            }
        }
    }
}
