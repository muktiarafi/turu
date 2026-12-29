package com.muktiarafi.turu

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import androidx.compose.ui.graphics.toArgb

/** What [TabOverlay] says about the tab to show, from [tabOverlayState]. */
internal enum class TabOverlayState {
    /** The tab draws, or there's none to draw. */
    HIDDEN,

    /** It's starting, or coming back after Android stopped it. */
    STARTING,

    /** Its engine still hasn't said it's up after [SlotRecovery.SLOW_START_MS]. It may yet. */
    SLOW,

    /** It ended each time it was started: nothing more happens by itself. */
    FAILED,

    /** It runs, but couldn't draw in the window, also when asked again. */
    UNSHOWN,
}

/** Whether something shows where the game goes: only while the activity is started, a tab is targeted, and no ready slot draws. */
internal fun shouldShowOverlay(
    activityStarted: Boolean,
    target: Int,
    attached: Int?,
    ready: Set<Int>,
): Boolean = activityStarted && target != 0 && (attached == null || attached !in ready)

/**
 * What [TabOverlay] shows. [gaveUp]: the target's recovery is past its attempts
 * ([SlotRecovery.hasGivenUp]); [waitedMs]: how long its engine has been starting, if it is
 * ([SlotRecovery.waitedForEngine]); [covered]: the headless cockpit shows there, and says that the
 * tab is starting, but not that it's slow or failed; [unshown]: the target couldn't draw in the
 * window each time it was asked (the cockpit has no use for its picture).
 */
internal fun tabOverlayState(
    activityStarted: Boolean,
    target: Int,
    attached: Int?,
    ready: Set<Int>,
    gaveUp: Boolean,
    waitedMs: Long?,
    covered: Boolean = false,
    unshown: Boolean = false,
): TabOverlayState = when {
    !shouldShowOverlay(activityStarted, target, attached, ready) -> TabOverlayState.HIDDEN
    gaveUp -> TabOverlayState.FAILED
    waitedMs != null && waitedMs >= SlotRecovery.SLOW_START_MS -> TabOverlayState.SLOW
    covered -> TabOverlayState.HIDDEN
    unshown && target in ready -> TabOverlayState.UNSHOWN
    else -> TabOverlayState.STARTING
}

/**
 * What shows where the game goes while no slot draws there: a tab starting, coming back after
 * Android stopped it, or a new surface on its way (the activity's process has no GPU of its own to
 * draw anything), and a tab that doesn't come up or can't draw, with Try again. A plain view over the surface.
 */
internal class TabOverlay(context: Context, density: Float, onRetry: () -> Unit) : FrameLayout(context) {
    private val spinner = ProgressBar(context).apply {
        isIndeterminate = true
        // The text says it.
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    private val message = TextView(context).apply {
        setTextColor(Turu.Text.toArgb())
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
        gravity = Gravity.CENTER
        maxWidth = (320 * density).toInt()
        setPadding(0, (12 * density).toInt(), 0, 0)
        accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
    }

    private val retry = Button(context).apply {
        text = "Try again"
        isAllCaps = false
        setTextColor(Turu.Text.toArgb())
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
        minHeight = (48 * density).toInt()
        val (side, top) = (24 * density).toInt() to (12 * density).toInt()
        setPadding(side, top, side, top)
        stateListAnimator = null
        val shape = { color: Int ->
            GradientDrawable().apply {
                cornerRadius = 24 * density
                setColor(color)
            }
        }
        background = RippleDrawable(
            ColorStateList.valueOf(Turu.Accent.copy(alpha = 0.4f).toArgb()),
            shape(Turu.AccentTint.toArgb()),
            shape(Turu.Text.toArgb()),
        )
        setOnClickListener { onRetry() }
    }

    init {
        setBackgroundColor(Turu.Panel.toArgb())
        visibility = View.GONE
        // Touches here are no slot's: its game isn't there to be touched.
        isClickable = true
        isFocusable = false
        // Its text and button are, not the view itself.
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        val column = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            addView(spinner)
            addView(message)
            addView(
                retry,
                LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
                    topMargin = (16 * density).toInt()
                },
            )
        }
        // Scrolls where it doesn't fit: a phone held sideways, in split screen, with large text.
        val scroll = ScrollView(context).apply {
            isFillViewport = true
            isFocusable = false
            addView(column, LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        }
        addView(scroll, LayoutParams(MATCH_PARENT, MATCH_PARENT))
    }

    /** What's shown now. */
    var state = TabOverlayState.HIDDEN
        set(value) {
            if (field == value) return
            field = value
            // Shown first: TalkBack reads out what changes in a view that's there.
            visibility = if (value == TabOverlayState.HIDDEN) View.GONE else View.VISIBLE
            when (value) {
                TabOverlayState.HIDDEN -> {}
                TabOverlayState.STARTING -> message.text = "Starting tab…"
                TabOverlayState.SLOW ->
                    message.text = "This tab is taking longer than usual to start. Keep waiting if scripts are still downloading, or try again."
                TabOverlayState.FAILED ->
                    message.text = "This tab couldn't start. Try again, or restart Turu if it keeps failing."
                TabOverlayState.UNSHOWN ->
                    message.text = "This tab's game can't be shown, but the tab is still running. Try again, or close the tab and open it again if it keeps failing."
            }
            val over = value == TabOverlayState.FAILED || value == TabOverlayState.UNSHOWN
            spinner.visibility = if (over) View.GONE else View.VISIBLE
            retry.visibility = if (over || value == TabOverlayState.SLOW) View.VISIBLE else View.GONE
        }

    /** Keeps the text and the button off the [left] and [right] pixels, the rail's and the cutouts'. */
    fun keepClear(left: Int, right: Int) {
        val margin = (16 * resources.displayMetrics.density).toInt()
        setPadding(left + margin, margin, right + margin, margin)
    }
}
