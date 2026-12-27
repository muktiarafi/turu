package com.muktiarafi.turu

import com.muktiarafi.turu.models.ClientUpdateView
import com.muktiarafi.turu.models.Control
import com.muktiarafi.turu.models.InstallWay
import com.muktiarafi.turu.models.NewRelease
import com.muktiarafi.turu.models.ShellUpdateView
import com.muktiarafi.turu.models.UpdateStatus
import com.muktiarafi.turu.models.UpdateStep
import com.muktiarafi.turu.models.UpdateView
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UpdatePanelStateTest {
    private fun snapshot(
        checked: Boolean = true,
        releaseVersion: String? = "0.5.0-beta.5",
        step: UpdateStep? = null,
        statusText: String = "",
    ): ShellUpdateView {
        val release = releaseVersion?.let {
            NewRelease(version = it, prerelease = true, notesUrl = "https://example.com")
        }
        val badge = releaseVersion?.let {
            UpdateView(
                version = it,
                busy = statusText.takeIf { step == UpdateStep.WORKING },
                waiting = step == UpdateStep.WAITING,
                failed = statusText.takeIf { step == UpdateStep.FAILED },
            )
        }
        return ShellUpdateView(
            checked = checked,
            badge = badge,
            page = ClientUpdateView(
                app = "Turu",
                current = "0.5.0-beta.4",
                release = release,
                way = InstallWay.PACKAGE,
                status = step?.let { UpdateStatus(it, statusText) },
                installLabel = "Download & install",
                install = Control(enabled = step != UpdateStep.WORKING && step != UpdateStep.HELD, reason = ""),
                onQuit = Control(enabled = false, reason = ""),
                linkLabel = "",
                linkUrl = "",
                footnote = "",
            ),
        )
    }

    @Test
    fun staleReloadDoesNotOverwriteNewerPush() {
        val state = UpdatePanelState()
        val captured = state.version

        // Push arrives while a background reload is in flight.
        state.applyPush(snapshot(checked = true, releaseVersion = "0.5.0-beta.5"))
        assertTrue(state.checked)
        assertEquals("0.5.0-beta.5", state.badge?.version)

        // Stale reload must be rejected.
        assertFalse(state.applyReload(captured, snapshot(checked = false, releaseVersion = null)))
        assertTrue(state.checked)
        assertEquals("0.5.0-beta.5", state.badge?.version)

        // Fresh reload applies cleanly.
        assertTrue(state.applyReload(state.version, snapshot(checked = true, releaseVersion = "0.5.0-beta.6")))
        assertEquals("0.5.0-beta.6", state.badge?.version)
    }

    @Test
    fun overlappingReloadsKeepNewestSnapshot() {
        val state = UpdatePanelState()
        val captured = state.version

        // Two FIFO reloads capture the same push generation; the second (fresher) must still apply.
        assertTrue(state.applyReload(captured, snapshot(step = UpdateStep.HELD, statusText = "busy")))
        assertEquals(UpdateStep.HELD, state.view?.status?.step)
        assertTrue(state.applyReload(captured, snapshot(step = null)))
        assertNull(state.view?.status)
        assertTrue(state.view?.install?.enabled == true)
    }

    @Test
    fun startingClearsAcrossEveryTerminalOrActiveTransition() {
        val state = UpdatePanelState()
        state.applyPush(snapshot())

        for (step in listOf(UpdateStep.WORKING, UpdateStep.FAILED, UpdateStep.HELD, UpdateStep.WAITING)) {
            state.beginInstall(onQuit = false)
            assertEquals(false, state.starting)
            state.applyPush(snapshot(step = step, statusText = "x"))
            assertNull("starting should clear on $step", state.starting)
        }

        // Release disappearing clears starting.
        state.beginInstall(onQuit = false)
        state.applyPush(snapshot(releaseVersion = null))
        assertNull(state.starting)

        // Rapid cancel returning to Idle clears starting when install reload completes.
        state.applyPush(snapshot())
        state.beginInstall(onQuit = false)
        state.clearStartingIfIdle()
        assertNull(state.starting)
    }

    @Test
    fun validationErrorShowsOnlyWhenStatusIsNotAlreadyFailed() {
        val state = UpdatePanelState()
        state.applyPush(snapshot())
        state.installCallFailed("Stop the running script first")
        assertEquals("Stop the running script first", state.visibleError())
        assertNull(state.starting)

        // Failed view status supersedes panel error so the message isn't shown twice.
        state.applyPush(snapshot(step = UpdateStep.FAILED, statusText = "Checksum mismatch"))
        assertNull(state.visibleError())
    }
}
