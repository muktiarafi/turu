package com.muktiarafi.turu

import android.content.Context
import android.graphics.Color
import android.graphics.Rect
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.text.Editable
import android.text.InputFilter
import android.text.InputType
import android.text.TextWatcher
import android.text.method.PasswordTransformationMethod
import android.util.TypedValue
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import androidx.annotation.DoNotInline
import androidx.annotation.RequiresApi
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat

/** Where a [NativeField]'s edits go: the game's focused text field, or Turu's own text box. */
interface FieldTarget {
    /** The text or the selection changed (UTF-16 units). */
    fun edited(text: String, start: Int, end: Int)

    /** The keyboard's Send (or Enter) in a one-line field. */
    fun enter()

    /** Back: done typing, the field's owner loses the focus. */
    fun closed()
}

/** What a [NativeField] is for: a password (dots), at most `max` characters (0: no limit), several lines, a number. */
data class FieldStyle(
    val password: Boolean = false,
    val max: Int = 0,
    val hint: String = "",
    val lines: Boolean = false,
    val number: Boolean = false,
)

/**
 * A text field being typed in, as a real Android text field just above the soft keyboard (as
 * AQW's own Android launcher does): the keyboard covers the field, and a native one gets
 * Android's own caret, selection handles, text toolbar (Cut, Copy, Paste, Select all, Translate,
 * Share), suggestions, autocorrect, autofill and clipboard. Turu has one for the game's text
 * fields and one for Turu's own text boxes (egui's).
 *
 * The Rust side shows it when a field takes the focus, with that field's text and selection
 * (`game_field.rs`, `ui_field.rs`), and keeps it in step when the field changes. Each edit here
 * goes to [target]; the keyboard's Send (or Enter) presses Enter there; Back or a tap outside
 * ends typing and the field loses the focus.
 *
 * Placed as a view along the bottom of [activity], over GameActivity's SurfaceView, with bottom
 * padding matching the keyboard's height from window insets (`adjustNothing`). See
 * docs/ANDROID_NATIVE_UI.md.
 */
internal class NativeField(
    private val activity: TuruActivity,
    private val target: FieldTarget,
) {
    /** The strip while it's up: the field and its count. */
    private var bar: LinearLayout? = null
    private var edit: Field? = null
    private var count: TextView? = null
    private var max = 0

    /** Whether the field is up, and for what kind of field. */
    val shown: Boolean get() = bar != null
    var style = FieldStyle()
        private set

    /** Setting what the field's owner holds: not an edit to send back. */
    private var fromOwner = false

    /** Puts the strip on screen along the bottom, above the keyboard and clear of camera cutouts. */
    private fun attach(bar: LinearLayout) {
        bar.setOnApplyWindowInsetsListener { view, insets ->
            val keyboard = keyboardHeight(insets)
            keyboardMoved(keyboard)
            val (cutoutLeft, cutoutRight) = cutoutInsets(insets)
            view.setPadding(dp(16) + cutoutLeft, dp(4), dp(16) + cutoutRight, dp(4) + keyboard)
            insets
        }
        val content = activity.findViewById<ViewGroup>(android.R.id.content)
        val place = FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.WRAP_CONTENT,
            Gravity.BOTTOM,
        )
        content.addView(bar, place)
        bar.requestApplyInsets()
    }

    /** Takes the strip off screen, `field` its text field (the keyboard goes with it). */
    private fun detach(bar: LinearLayout, field: EditText?) {
        val methods = activity.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        methods.hideSoftInputFromWindow(bar.windowToken, 0)
        field?.clearFocus()
        (bar.parent as? ViewGroup)?.removeView(bar)
        // What the keyboard types into when no field is up.
        activity.focusSurface()
    }

    /**
     * Whether a finger down at `x`, `y` (on the screen) missed the field while it's up: then it
     * closes, as Back does ([TuruActivity.dispatchTouchEvent]).
     */
    fun touchedOutside(x: Float, y: Float): Boolean {
        val bar = bar ?: return false
        if (!bar.isLaidOut) return false
        return !area(bar).contains(x.toInt(), y.toInt())
    }

    /**
     * Whether a finger down at `x`, `y` (on the screen) landed on the field while it's up: then the
     * touch is the field's (moving the cursor, selecting, the text toolbar), not the game's
     * ([TuruActivity.dispatchTouchEvent]).
     */
    fun touchedInside(x: Float, y: Float): Boolean {
        val bar = bar ?: return false
        if (!bar.isLaidOut) return false
        return area(bar).contains(x.toInt(), y.toInt())
    }

    private fun area(bar: LinearLayout): Rect = Rect().also { bar.getGlobalVisibleRect(it) }

    /** Shows the field with `text`, `start`..`end` selected (UTF-16 units, as the owner's). */
    fun show(text: String, start: Int, end: Int, style: FieldStyle) {
        hide(false)
        keyboardUp = false
        this.style = style
        val password = style.password
        val max = style.max
        this.max = max
        val field = Field(activity, this)
        if (style.lines) {
            field.isSingleLine = false
            field.maxLines = 4
            field.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE or
                InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        } else {
            // Single line first: it sets its own transformation, over a password's dots.
            field.isSingleLine = true
            field.inputType = when {
                password -> InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
                style.number -> InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_SIGNED or
                    InputType.TYPE_NUMBER_FLAG_DECIMAL
                else -> InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_AUTO_CORRECT
            }
        }
        if (password) {
            field.transformationMethod = PasswordTransformationMethod.getInstance()
        }
        // Landscape: the field here, not the keyboard's full-screen editor. Several lines: Enter
        // starts a new one.
        val action = if (style.lines) EditorInfo.IME_ACTION_NONE else EditorInfo.IME_ACTION_SEND
        field.imeOptions = action or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN
        if (max > 0) {
            field.filters = arrayOf(InputFilter.LengthFilter(max))
        }
        field.setTextSize(TypedValue.COMPLEX_UNIT_SP, 18f)
        field.setTextColor(TEXT)
        field.setHintTextColor(MUTED)
        field.hint = style.hint
        field.highlightColor = ACCENT and 0x00FFFFFF or 0x66000000
        field.background = null
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            field.textCursorDrawable = GradientDrawable().apply {
                setColor(ACCENT)
                setSize(dp(2), 0)
            }
            field.textSelectHandle?.setTint(ACCENT)
            field.textSelectHandleLeft?.setTint(ACCENT)
            field.textSelectHandleRight?.setTint(ACCENT)
        }
        field.setOnEditorActionListener { _, editorAction, event ->
            val enter = event?.keyCode == KeyEvent.KEYCODE_ENTER && event.action == KeyEvent.ACTION_DOWN
            val send = editorAction == EditorInfo.IME_ACTION_SEND || editorAction == EditorInfo.IME_ACTION_DONE
            if (!style.lines && (send || enter)) {
                target.enter()
                true
            } else {
                false
            }
        }
        val count = TextView(activity).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setTextColor(MUTED)
            setPadding(dp(12), 0, 0, 0)
            visibility = if (max > 0) View.VISIBLE else View.GONE
        }
        val bar = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(CARD)
            setPadding(dp(16), dp(4), dp(16), dp(4))
            addView(field, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
            addView(count, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT))
        }
        this.bar = bar
        this.edit = field
        this.count = count
        set(text, start, end)
        field.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
            override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {}
            override fun afterTextChanged(s: Editable?) {
                showCount()
                edited()
            }
        })
        attach(bar)
        field.requestFocus()
        field.post {
            if (edit !== field) return@post
            // Laid out now: the text scrolled to the caret at the field's real width.
            set(field.text.toString(), field.selectionStart, field.selectionEnd)
            field.scrollTo(0, 0)
            field.bringPointIntoView(field.selectionEnd)
            WindowCompat.getInsetsController(activity.window, field).show(WindowInsetsCompat.Type.ime())
        }
    }

    /** The owner changed its field: shows its `text` and selection, unless that's what's here. */
    fun update(text: String, start: Int, end: Int) {
        val field = edit ?: return
        if (field.text.toString() == text && field.selectionStart == start && field.selectionEnd == end) {
            return
        }
        set(text, start, end)
    }

    /** Hides the field; `close` tells its owner too (the user closed it). */
    fun hide(close: Boolean = false) {
        val bar = bar ?: return
        this.bar = null
        val field = edit
        edit = null
        count = null
        detach(bar, field)
        if (close) {
            target.closed()
        }
    }

    /** The user closed the field (Back, a tap outside): its owner loses the focus. */
    fun close() = hide(true)

    private fun set(text: String, start: Int, end: Int) {
        val field = edit ?: return
        fromOwner = true
        try {
            if (field.text.toString() != text) {
                field.setText(text)
            }
            val length = field.text.length
            field.setSelection(start.coerceIn(0, length), end.coerceIn(0, length))
        } finally {
            fromOwner = false
        }
        showCount()
    }

    private fun showCount() {
        val field = edit ?: return
        if (max > 0) {
            count?.text = "${field.text.length}/$max"
            count?.setTextColor(if (field.text.length >= max) DANGER else MUTED)
        }
    }

    /** The text or the selection changed here: the owner's field takes it. */
    fun edited() {
        val field = edit ?: return
        if (fromOwner) {
            return
        }
        target.edited(field.text.toString(), field.selectionStart, field.selectionEnd)
    }

    /** Whether the keyboard has been up since the strip showed ([keyboardMoved]). */
    private var keyboardUp = false

    /**
     * The keyboard is `height` pixels tall now (0: down), from the window's insets ([attach]'s
     * listener). Its going down while the strip is up closes the strip, as Back does: with gesture
     * navigation Back reaches the keyboard alone, which hides itself and never passes it to the
     * field ([Field.onKeyPreIme]), and the keyboard's own hide key does the same.
     */
    private fun keyboardMoved(height: Int) {
        val up = height > 0
        if (keyboardUp && !up && bar != null) {
            activity.window.decorView.post { if (bar != null) close() }
        }
        keyboardUp = up
    }

    private fun dp(value: Int): Int = (value * activity.resources.displayMetrics.density).toInt()

    /**
     * An EditText that says when its selection moves (the owner's caret follows), and closes on
     * Back: the keyboard going down alone doesn't (a hardware keyboard's key hides it).
     */
    private class Field(context: Context, private val owner: NativeField) : EditText(context) {
        override fun onKeyPreIme(keyCode: Int, event: KeyEvent): Boolean {
            if (keyCode == KeyEvent.KEYCODE_BACK && event.action == KeyEvent.ACTION_UP) {
                owner.close()
                return true
            }
            return super.onKeyPreIme(keyCode, event)
        }

        override fun onSelectionChanged(selStart: Int, selEnd: Int) {
            super.onSelectionChanged(selStart, selEnd)
            // Called from EditText's constructor too, before `owner` is set.
            @Suppress("SENSELESS_COMPARISON")
            if (owner != null) {
                owner.edited()
            }
        }
    }

    companion object {
        // Turu's egui colours (`egui_ui/src/gui/turu/theme.rs`).
        private val CARD = Color.rgb(24, 27, 37)
        private val TEXT = Color.rgb(232, 234, 242)
        private val MUTED = Color.rgb(140, 146, 166)
        private val DANGER = Color.rgb(0xEF, 0x44, 0x44)
        private val ACCENT = Color.rgb(0x7C, 0x6C, 0xF0)

        /** The soft keyboard's height in `insets`, 0 while it's down. */
        fun keyboardHeight(insets: WindowInsets): Int {
            val compat = WindowInsetsCompat.toWindowInsetsCompat(insets)
            val ime = WindowInsetsCompat.Type.ime()
            return if (compat.isVisible(ime)) compat.getInsets(ime).bottom else 0
        }

        /** How far a display cutout reaches in from the left and right edges (0 without one). */
        fun cutoutInsets(insets: WindowInsets): Pair<Int, Int> =
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) Api28.cutout(insets) else 0 to 0
    }

    @RequiresApi(Build.VERSION_CODES.P)
    private object Api28 {
        @DoNotInline
        fun cutout(insets: WindowInsets): Pair<Int, Int> {
            val cutout = insets.displayCutout
            return (cutout?.safeInsetLeft ?: 0) to (cutout?.safeInsetRight ?: 0)
        }
    }
}
