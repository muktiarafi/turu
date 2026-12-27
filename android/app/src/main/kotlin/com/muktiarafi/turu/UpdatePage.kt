package com.muktiarafi.turu

import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.LinearWavyProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.muktiarafi.turu.models.ClientUpdateView
import com.muktiarafi.turu.models.InstallWay
import com.muktiarafi.turu.models.ShellUpdateView
import com.muktiarafi.turu.models.UpdateStep
import com.muktiarafi.turu.models.UpdateView
import kotlinx.serialization.json.Json
import java.util.concurrent.Executors

/**
 * Pure state-transition rules for [UpdatePanel], preventing stale background reloads from
 * overwriting newer pushed snapshots and ensuring [starting] never sticks.
 */
internal class UpdatePanelState {
    var version = 0L
        private set
    var checked = false
        private set
    var badge: UpdateView? = null
        private set
    var view: ClientUpdateView? = null
        private set
    var error: String? = null
        private set
    var starting: Boolean? = null
        private set

    fun applyPush(snapshot: ShellUpdateView) {
        version++
        applySnapshot(snapshot)
    }

    /** Applies a reload result only if no newer push arrived since [capturedVersion] was read. */
    fun applyReload(capturedVersion: Long, snapshot: ShellUpdateView): Boolean {
        if (capturedVersion != version) return false
        applySnapshot(snapshot)
        return true
    }

    private fun applySnapshot(snapshot: ShellUpdateView) {
        checked = snapshot.checked
        badge = snapshot.badge
        view = snapshot.page
        val step = snapshot.page.status?.step
        if (snapshot.page.release == null ||
            step == UpdateStep.WORKING ||
            step == UpdateStep.FAILED ||
            step == UpdateStep.HELD ||
            step == UpdateStep.WAITING
        ) {
            starting = null
        }
        if (step == UpdateStep.WORKING || step == UpdateStep.FAILED) {
            error = null
        }
    }

    fun beginInstall(onQuit: Boolean) {
        error = null
        starting = onQuit
    }

    fun installCallFailed(message: String) {
        error = message
        starting = null
    }

    /** Clears [starting] if the install call returned without error and the snapshot settled at Idle. */
    fun clearStartingIfIdle() {
        if (view?.status?.step == null) {
            starting = null
        }
    }

    fun visibleError(): String? = error?.takeUnless { view?.status?.step == UpdateStep.FAILED }
}

/**
 * Update Turu's shell-owned state (`android/src/shell_updates.rs`, `native_shell::ShellUpdateView`).
 * Checks, the rail badge, and APK downloads run in the shell process (which never runs Ruffle),
 * so updates stay reachable and installable even with 0 tabs open or while slots crash-loop.
 */
class UpdatePanel {
    private val state = UpdatePanelState()

    var checked by mutableStateOf(false)
        private set
    var badge by mutableStateOf<UpdateView?>(null)
        private set
    var view by mutableStateOf<ClientUpdateView?>(null)
        private set
    var error by mutableStateOf<String?>(null)
        private set

    /** Which button was tapped (false: install, true: on quit), until the view says it works. */
    var starting by mutableStateOf<Boolean?>(null)
        private set

    private val work = Executors.newSingleThreadExecutor { Thread(it, "Turu Update Panel") }
    private val main = Handler(Looper.getMainLooper())
    private val json = Json { ignoreUnknownKeys = true }

    @Volatile
    private var stopped = false

    private fun sync() {
        checked = state.checked
        badge = state.badge
        view = state.view
        error = state.visibleError()
        starting = state.starting
    }

    fun stop() {
        stopped = true
        main.removeCallbacksAndMessages(null)
        work.shutdownNow()
    }

    /** Applies a [ShellUpdateView] snapshot pushed from Rust on the main thread. */
    fun apply(snapshot: ShellUpdateView) {
        state.applyPush(snapshot)
        sync()
    }

    /** Refreshes the snapshot from the shell process off the main thread. */
    fun reload(afterInstall: Boolean = false) {
        if (stopped) return
        val capturedVersion = state.version
        runCatching {
            work.execute {
                val read = runCatching { json.decodeFromString(ShellUpdateView.serializer(), nativeUpdateView()) }
                main.post {
                    if (stopped) return@post
                    read.onSuccess { snapshot ->
                        state.applyReload(capturedVersion, snapshot)
                        if (afterInstall) state.clearStartingIfIdle()
                        sync()
                    }.onFailure {
                        Log.e(TAG, "Shell update view doesn't decode: $it")
                        if (afterInstall) {
                            state.clearStartingIfIdle()
                            sync()
                        }
                    }
                }
            }
        }
    }

    fun checkNow() {
        if (stopped) return
        nativeUpdateCheck()
    }

    fun install(onQuit: Boolean) {
        if (stopped) return
        state.beginInstall(onQuit)
        sync()
        runCatching {
            work.execute {
                val err = runCatching { nativeUpdateInstall() }.getOrElse { it.message ?: it.toString() }
                main.post {
                    if (stopped) return@post
                    if (err != null) {
                        state.installCallFailed(err)
                        sync()
                    }
                    reload(afterInstall = err == null)
                }
            }
        }.onFailure {
            state.installCallFailed(it.message ?: it.toString())
            sync()
        }
    }

    companion object {
        private const val TAG = "turu"

        init {
            System.loadLibrary("turu_android")
        }

        @JvmStatic
        private external fun nativeUpdateView(): String

        @JvmStatic
        private external fun nativeUpdateCheck()

        @JvmStatic
        private external fun nativeUpdateInstall(): String?
    }
}

/**
 * Update Turu (docs/UI.md, "Native shells"), from the rail's Update and More's: the new version
 * leads, with the one installed and the release notes; then what the install is doing or why it
 * waits, the one filled button, and how the package is checked. ⋮: Full window.
 */
@Composable
fun UpdatePage(state: ShellState, panel: UpdatePanel, fullWindow: () -> Unit) {
    LaunchedEffect(Unit) { panel.reload() }
    val view = panel.view
    val context = LocalContext.current
    Column(Modifier.fillMaxSize()) {
        PageBar("Update ${view?.app ?: "Turu"}", onBack = { state.back() }) {
            FullWindowMenu("Classic desktop layout", fullWindow)
        }
        if (view == null || (!panel.checked && view.release == null)) {
            Text(
                "Loading…",
                color = Turu.Muted,
                modifier = Modifier.padding(20.dp),
            )
            return@Column
        }
        val release = view.release
        if (release == null) {
            // Installed meanwhile, or a check found none: the egui window closes; here the page says so.
            Column(Modifier.padding(horizontal = 20.dp, vertical = 12.dp)) {
                Text("${view.app} ${view.current} is up to date", style = MaterialTheme.typography.titleMedium)
                Text(
                    "You're on the latest version. ${view.app} checks for updates at launch and every 6 hours.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = Turu.Muted,
                    modifier = Modifier.padding(top = 4.dp),
                )
            }
            return@Column
        }
        Column(
            Modifier
                .weight(1f)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp)
                .padding(top = 4.dp, bottom = 16.dp),
        ) {
            Text("${view.app} ${release.version}", style = MaterialTheme.typography.headlineSmall)
            Row(Modifier.padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                if (release.prerelease) {
                    Surface(color = Turu.Card, shape = MaterialTheme.shapes.small, modifier = Modifier.padding(end = 8.dp)) {
                        Text(
                            "Pre-release",
                            style = MaterialTheme.typography.labelMedium,
                            color = Turu.Warning,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                        )
                    }
                }
                Text("You have ${view.current}", style = MaterialTheme.typography.bodyMedium, color = Turu.Muted)
            }
            TextButton(
                onClick = { openLink(context, release.notesUrl) },
                // Its label lines up with the heading; the button's own padding stays for the touch.
                modifier = Modifier.padding(top = 4.dp).offset(x = (-12).dp).heightIn(min = 48.dp),
            ) { Text("View release notes") }

            Status(view, panel)

            val busy = view.status?.step == UpdateStep.WORKING || panel.starting != null
            when (view.way) {
                InstallWay.PACKAGE, InstallWay.INPLACE -> {
                    Button(
                        onClick = { panel.install(onQuit = false) },
                        enabled = view.install.enabled && !busy,
                        modifier = Modifier.fillMaxWidth().padding(top = 16.dp).heightIn(min = 48.dp),
                    ) {
                        if (panel.starting == false) {
                            CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = Turu.Text)
                        } else {
                            Text(view.installLabel)
                        }
                    }
                    // The status says why it waits; a reason it doesn't already give goes here.
                    if (!view.install.enabled && view.status == null) Reason(view.install.reason)
                    if (view.way == InstallWay.INPLACE) {
                        OutlinedButton(
                            onClick = { panel.install(onQuit = true) },
                            enabled = view.onQuit.enabled && !busy,
                            modifier = Modifier.fillMaxWidth().padding(top = 8.dp).heightIn(min = 48.dp),
                        ) { Text("Update when I quit") }
                    }
                }
                InstallWay.LINK, InstallWay.NOPACKAGE -> if (view.linkUrl.isNotEmpty()) {
                    Button(
                        onClick = { openLink(context, view.linkUrl) },
                        modifier = Modifier.fillMaxWidth().padding(top = 16.dp).heightIn(min = 48.dp),
                    ) { Text(view.linkLabel) }
                }
            }
            panel.error?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = Turu.Danger, modifier = Modifier.padding(top = 8.dp))
            }
            if (view.footnote.isNotEmpty()) {
                Text(
                    view.footnote,
                    style = MaterialTheme.typography.bodySmall,
                    color = Turu.Muted,
                    modifier = Modifier.padding(top = 16.dp),
                )
            }
        }
    }
}

/** What the install does (a wave while it works), what it waits for, or how it failed. */
@Composable
private fun Status(view: ClientUpdateView, panel: UpdatePanel) {
    val status = view.status
    val text = status?.text ?: if (panel.starting != null) "Starting download…" else return
    val step = status?.step ?: UpdateStep.WORKING
    val color = when (step) {
        UpdateStep.WORKING -> Turu.Text
        UpdateStep.WAITING -> Turu.Success
        UpdateStep.FAILED -> Turu.Danger
        UpdateStep.HELD -> Turu.Muted
    }
    Column(
        Modifier
            .fillMaxWidth()
            .padding(top = 12.dp)
            .semantics { liveRegion = LiveRegionMode.Polite },
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        // The dot sits on the first line, since a failure's text can run to several.
        Row(verticalAlignment = Alignment.Top) {
            if (step != UpdateStep.WORKING) {
                Surface(color = color, shape = CircleShape, modifier = Modifier.padding(top = 6.dp, end = 10.dp).size(8.dp)) {}
            }
            Text(text, style = MaterialTheme.typography.bodyMedium, color = color)
        }
        if (step == UpdateStep.WORKING) {
            LinearWavyProgressIndicator(Modifier.fillMaxWidth(), color = Turu.Accent, trackColor = Turu.Track)
        }
    }
}

@Composable
private fun Reason(text: String, color: Color = Turu.Muted) {
    if (text.isEmpty()) return
    Text(text, style = MaterialTheme.typography.bodySmall, color = color, modifier = Modifier.padding(top = 6.dp))
}
