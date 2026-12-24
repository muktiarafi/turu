package com.muktiarafi.turu

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.ButtonGroupDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ToggleButton
import androidx.compose.material3.ToggleButtonDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

/**
 * One of a few, as Material 3 Expressive's connected button group (it takes the place of
 * segmented buttons): the buttons share the width, the outer ends round, and the chosen one
 * takes the accent tint and rounds fully. Each reads out as a radio button.
 *
 * With [scroll], each button is as wide as its label and the row scrolls when they don't all fit,
 * keeping the chosen one in view: for more options than a shared width can name.
 *
 * [description] names a button whose label is a symbol ("≥" reads "At least").
 */
@Composable
fun <T> ConnectedChoice(
    options: List<T>,
    selected: T,
    onPick: (T) -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    description: ((T) -> String)? = null,
    scroll: Boolean = false,
    label: @Composable RowScope.(T) -> Unit,
) {
    val colors = ToggleButtonDefaults.colors(
        // A step above the card: with no outline, the unchosen buttons still read as buttons.
        containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = Turu.Muted,
        checkedContainerColor = Turu.AccentTint,
        checkedContentColor = Turu.Text,
    )
    val chosen = remember { BringIntoViewRequester() }
    if (scroll) LaunchedEffect(selected) { chosen.bringIntoView() }
    val row = if (scroll) modifier.horizontalScroll(rememberScrollState()) else modifier
    Row(row, horizontalArrangement = Arrangement.spacedBy(ButtonGroupDefaults.ConnectedSpaceBetween)) {
        options.forEachIndexed { i, option ->
            val checked = option == selected
            ToggleButton(
                checked = checked,
                onCheckedChange = { if (!checked) onPick(option) },
                enabled = enabled,
                shapes = when (i) {
                    0 -> ButtonGroupDefaults.connectedLeadingButtonShapes()
                    options.lastIndex -> ButtonGroupDefaults.connectedTrailingButtonShapes()
                    else -> ButtonGroupDefaults.connectedMiddleButtonShapes()
                },
                colors = colors,
                contentPadding = PaddingValues(horizontal = 8.dp),
                modifier = (if (scroll) Modifier.widthIn(min = 48.dp) else Modifier.weight(1f))
                    .then(if (scroll && checked) Modifier.bringIntoViewRequester(chosen) else Modifier)
                    .heightIn(min = 48.dp)
                    .semantics {
                        role = Role.RadioButton
                        description?.let { contentDescription = it(option) }
                    },
            ) { label(option) }
        }
    }
}
