package io.github.defvs.sazanami.settings

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ListItem
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.jsonPrimitive
import java.util.Locale
import kotlin.math.roundToLong

/**
 * The node's settings (`GET /api/settings`), one key sent at a time (`POST /api/settings {key: value}`), as rows: a
 * switch, a number, a text, a list, a choice. A key the node runs with an older value of shows [PendingRestart]; a
 * refusal shows under its row (the node's message starts with the key).
 */
@Stable
class NodeSettings(private val api: SznApi, private val polled: Polled<SettingsAnswer>) {
    /** The last refusal: its key and its text. */
    var refusal by mutableStateOf<Pair<String, String>?>(null)
        private set

    val answer: SettingsAnswer? get() = polled.value

    fun value(key: String): JsonElement? = polled.value?.settings?.get(key)

    fun pending(key: String): Boolean = polled.value?.pending?.contains(key) == true

    suspend fun set(key: String, v: JsonElement): Boolean {
        return when (val r = api.post<SettingsAnswer, Map<String, JsonElement>>("/api/settings", mapOf(key to v))) {
            is ApiResult.Ok -> {
                polled.value = r.value
                if (refusal?.first == key) refusal = null
                true
            }
            is ApiResult.Failure -> {
                val m = r.message
                val text = m.removePrefix("$key: ").replaceFirstChar { it.uppercase() }
                refusal = key to text
                false
            }
        }
    }

    @Composable
    private fun Under(key: String) {
        Column {
            if (pending(key)) PendingRestart(onRestarted = { polled.reload() })
            val r = refusal
            if (r != null && r.first == key) ErrorLine(r.second)
        }
    }

    /** A switch for a boolean key. */
    @Composable
    fun SwitchRow(key: String, label: String) {
        val scope = rememberCoroutineScope()
        val v = value(key)?.jsonPrimitive?.booleanOrNull
        ListItem(
            headlineContent = { Text(label) },
            supportingContent = if (pending(key) || refusal?.first == key) {
                { Under(key) }
            } else {
                null
            },
            trailingContent = { Switch(checked = v == true, onCheckedChange = null, enabled = v != null) },
            modifier = Modifier.toggleable(value = v == true, enabled = v != null, role = Role.Switch) { on ->
                scope.launch { set(key, JsonPrimitive(on)) }
            },
        )
    }

    /**
     * A number: the node's value divided by [factor], shown with [decimals] and [unit]; 0 shows [zero] when given.
     * Edited in a dialog.
     */
    @Composable
    fun NumberRow(
        key: String,
        label: String,
        unit: String = "",
        zero: String? = null,
        range: ClosedFloatingPointRange<Double> = 0.0..Double.MAX_VALUE,
        factor: Double = 1.0,
        decimals: Int = 0,
        alt: String? = null,
    ) {
        val scope = rememberCoroutineScope()
        val raw = value(key)
        val n = (raw as? JsonPrimitive)?.doubleOrNull?.div(factor)
        var editing by remember { mutableStateOf(false) }
        val shown = when {
            raw == null -> ""
            n == null -> alt ?: ""
            n == 0.0 && zero != null -> zero
            else -> format(n, decimals) + if (unit.isNotEmpty()) " $unit" else ""
        }
        ListItem(
            headlineContent = { Text(label) },
            supportingContent = {
                Column {
                    Text(shown)
                    Under(key)
                }
            },
            modifier = Modifier.clickable(enabled = n != null) { editing = true },
        )
        if (editing && n != null) {
            var text by remember { mutableStateOf(format(n, decimals)) }
            var bad by remember { mutableStateOf(false) }
            AlertDialog(
                onDismissRequest = { editing = false },
                title = { Text(label) },
                text = {
                    Column {
                        OutlinedTextField(
                            value = text,
                            onValueChange = {
                                text = it
                                bad = false
                            },
                            singleLine = true,
                            suffix = if (unit.isNotEmpty()) {
                                { Text(unit) }
                            } else {
                                null
                            },
                            isError = bad,
                            supportingText = if (zero != null) {
                                { Text(stringResource(R.string.set_zero_is, zero)) }
                            } else {
                                null
                            },
                            keyboardOptions = KeyboardOptions(
                                keyboardType = if (decimals > 0) KeyboardType.Decimal else KeyboardType.Number,
                            ),
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                },
                confirmButton = {
                    TextButton(onClick = {
                        val d = text.trim().replace(',', '.').toDoubleOrNull()
                        if (d == null || d < range.start || d > range.endInclusive) {
                            bad = true
                        } else {
                            editing = false
                            val stored = d * factor
                            val v = if (decimals == 0 || factor >= 1.0) JsonPrimitive(stored.roundToLong()) else JsonPrimitive(stored)
                            scope.launch { set(key, v) }
                        }
                    }) { Text(stringResource(R.string.set_save)) }
                },
                dismissButton = { TextButton(onClick = { editing = false }) { Text(stringResource(R.string.set_cancel)) } },
            )
        }
    }

    /** A text key, or a list key ([list]: comma-separated), edited in a dialog; empty shows [hint]. */
    @Composable
    fun TextRow(key: String, label: String, hint: String? = null, mono: Boolean = false, list: Boolean = false) {
        val scope = rememberCoroutineScope()
        val raw = value(key)
        val text = textOf(raw)
        var editing by remember { mutableStateOf(false) }
        ListItem(
            headlineContent = { Text(label) },
            supportingContent = {
                Column {
                    if (text.isEmpty()) {
                        Text(hint ?: "")
                    } else {
                        Text(text, fontFamily = if (mono) FontFamily.Monospace else null)
                    }
                    Under(key)
                }
            },
            modifier = Modifier.clickable(enabled = raw != null) { editing = true },
        )
        if (editing) {
            var t by remember { mutableStateOf(text) }
            AlertDialog(
                onDismissRequest = { editing = false },
                title = { Text(label) },
                text = {
                    OutlinedTextField(
                        value = t,
                        onValueChange = { t = it },
                        placeholder = hint?.let { { Text(it) } },
                        textStyle = androidx.compose.material3.LocalTextStyle.current.copy(
                            fontFamily = if (mono) FontFamily.Monospace else null,
                        ),
                        supportingText = if (list) {
                            { Text(stringResource(R.string.set_comma_list)) }
                        } else {
                            null
                        },
                        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false),
                        modifier = Modifier.fillMaxWidth(),
                    )
                },
                confirmButton = {
                    TextButton(onClick = {
                        editing = false
                        val v: JsonElement = if (list) {
                            JsonArray(t.split(",").map { it.trim() }.filter { it.isNotEmpty() }.map { JsonPrimitive(it) })
                        } else {
                            JsonPrimitive(t.trim())
                        }
                        scope.launch { set(key, v) }
                    }) { Text(stringResource(R.string.set_save)) }
                },
                dismissButton = { TextButton(onClick = { editing = false }) { Text(stringResource(R.string.set_cancel)) } },
            )
        }
    }

    /** A choice among [options] (value to label), in a dialog of radio buttons. */
    @Composable
    fun ChoiceRow(key: String, label: String, options: List<Pair<String, String>>, other: (JsonElement) -> String = { "" }) {
        val scope = rememberCoroutineScope()
        val raw = value(key)
        val current = (raw as? JsonPrimitive)?.contentOrNull
        val shown = options.firstOrNull { it.first == current }?.second ?: raw?.let(other) ?: ""
        var choosing by remember { mutableStateOf(false) }
        ListItem(
            headlineContent = { Text(label) },
            supportingContent = {
                Column {
                    Text(shown)
                    Under(key)
                }
            },
            modifier = Modifier.clickable(enabled = raw != null) { choosing = true },
        )
        if (choosing) {
            ChoiceDialog(label, options, current, onDismiss = { choosing = false }) { v ->
                choosing = false
                scope.launch { set(key, JsonPrimitive(v)) }
            }
        }
    }

    companion object {
        fun format(n: Double, decimals: Int): String =
            if (decimals == 0) n.roundToLong().toString() else String.format(Locale.getDefault(), "%.${decimals}f", n)

        fun textOf(v: JsonElement?): String = when (v) {
            null, JsonNull -> ""
            is JsonArray -> v.joinToString(", ") { (it as? JsonPrimitive)?.contentOrNull ?: it.toString() }
            is JsonPrimitive -> v.contentOrNull ?: ""
            else -> v.toString()
        }
    }
}

/** A dialog of radio buttons. */
@Composable
fun ChoiceDialog(
    title: String,
    options: List<Pair<String, String>>,
    current: String?,
    onDismiss: () -> Unit,
    onPick: (String) -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            Column {
                options.forEach { (v, l) ->
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .selectable(selected = v == current, role = Role.RadioButton) { onPick(v) }
                            .padding(vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RadioButton(selected = v == current, onClick = null)
                        Text(l, Modifier.padding(start = 16.dp))
                    }
                }
            }
        },
        confirmButton = {},
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.set_cancel)) } },
    )
}
