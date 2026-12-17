package io.github.defvs.sazanami.settings

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SuggestionChip
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.theme.ThemeMode
import io.github.defvs.sazanami.theme.ThemePrefs
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull

private const val GB = 1e9
private const val GIB = 1073741824.0
private const val MIB = 1048576.0

/** The name template's placeholders (as the desktop app offers them). */
val NAME_PLACEHOLDERS = listOf(
    "%artist%", "%albumartist%", "%album%", "%track%", "%tracknum%", "%disc%", "%label%", "%catalog%", "%date%", "%year%",
)

/** Settings, Node and app: every setting of the desktop app's Node pane that means something on a phone. */
@Composable
fun NodePane(nav: Navigator) {
    val services = LocalAppServices.current
    val api = services.api
    val polled = rememberPolled(everyMs = 0) { api.get<SettingsAnswer>("/api/settings") }
    val s = remember(api) { NodeSettings(api, polled) }
    Scaffold(topBar = { SznTopBar(stringResource(R.string.set_node), nav) }) { padding ->
        Column(
            Modifier
                .padding(padding)
                .verticalScroll(rememberScrollState()),
        ) {
            ErrorLine(polled.failure?.message, Modifier.padding(horizontal = 16.dp))

            SectionHeader(stringResource(R.string.set_sec_downloads))
            DownloadFolderRow(s, polled)
            s.SwitchRow("download_dir_shared", stringResource(R.string.set_share_downloaded))
            NameTemplateRow(s)
            s.ChoiceRow(
                "download_extras",
                stringResource(R.string.set_extras),
                listOf(
                    "auto" to stringResource(R.string.set_extras_auto),
                    "all" to stringResource(R.string.set_extras_all),
                    "none" to stringResource(R.string.set_extras_none),
                ),
                other = { v -> (v as? JsonArray)?.joinToString(", ") { roleName((it as? JsonPrimitive)?.contentOrNull) } ?: "" },
            )
            s.SwitchRow("download_embed_cover", stringResource(R.string.set_embed_cover))
            s.SwitchRow("download_apply_corrections", stringResource(R.string.set_apply_corrections))
            s.NumberRow("download_keep_free", stringResource(R.string.set_keep_free), unit = "GB", range = 0.0..100000.0, factor = GB)

            SectionHeader(stringResource(R.string.set_sec_network))
            s.NumberRow(
                "p2p_port",
                stringResource(R.string.set_port),
                zero = stringResource(R.string.set_any),
                range = 0.0..65535.0,
                alt = stringResource(R.string.set_from_listen),
            )
            s.SwitchRow("mdns", stringResource(R.string.set_mdns))
            s.SwitchRow("upnp", stringResource(R.string.set_upnp))
            s.SwitchRow("hole_punching", stringResource(R.string.set_hole_punching))
            s.SwitchRow("relay_server", stringResource(R.string.set_relay_server))
            s.NumberRow("upload_slots", stringResource(R.string.set_upload_slots), range = 1.0..64.0)
            s.NumberRow(
                "upload_rate",
                stringResource(R.string.set_upload_limit),
                unit = "kB/s",
                zero = stringResource(R.string.set_no_limit),
                range = 0.0..1000000.0,
                factor = 1000.0,
            )
            ListItem(
                trailingContent = { Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null) },
                modifier = Modifier.clickable { nav.navigate(Route.SettingsBackground) },
            ) { Text(stringResource(R.string.set_background)) }
            s.TextRow("api_listen", stringResource(R.string.set_api_address), mono = true)

            SectionHeader(stringResource(R.string.set_sec_feeds))
            s.NumberRow("sync_interval_secs", stringResource(R.string.set_sync_every), unit = "min", range = 1.0..1440.0, factor = 60.0)
            s.NumberRow("announce_per_hour", stringResource(R.string.set_announces), unit = stringResource(R.string.set_unit_an_hour), range = 1.0..100000.0)
            s.NumberRow("announce_tick_secs", stringResource(R.string.set_announce_every), unit = "s", range = 1.0..3600.0)
            s.NumberRow("record_budget", stringResource(R.string.set_dht_records), unit = "GB", range = 0.0..10000.0, factor = GB, decimals = 1)
            s.NumberRow("track_cache_bytes", stringResource(R.string.set_track_cache), unit = "GiB", range = 0.0..10000.0, factor = GIB, decimals = 1)
            s.NumberRow("outboard_cache_bytes", stringResource(R.string.set_outboard_cache), unit = "GiB", range = 0.0..10000.0, factor = GIB, decimals = 1)
            s.NumberRow("entry_cache_bytes", stringResource(R.string.set_entry_cache), unit = "MiB", range = 0.0..100000.0, factor = MIB)
            s.SwitchRow("accuraterip", stringResource(R.string.set_accuraterip))

            SectionHeader(stringResource(R.string.set_sec_addresses))
            s.TextRow("p2p_listen", stringResource(R.string.set_listen), hint = stringResource(R.string.set_every_interface), mono = true, list = true)
            s.TextRow("p2p_external", stringResource(R.string.set_external), hint = stringResource(R.string.set_none), mono = true, list = true)
            s.TextRow("bootstrap", stringResource(R.string.set_bootstrap), hint = stringResource(R.string.set_none), mono = true, list = true)
            s.TextRow("api_host_names", stringResource(R.string.set_api_host_names), hint = stringResource(R.string.set_none), mono = true, list = true)
            s.SwitchRow("assume_reachable", stringResource(R.string.set_assume_reachable))

            SectionHeader(stringResource(R.string.set_sec_import))
            s.SwitchRow("write_tag_fixes", stringResource(R.string.set_write_tag_fixes))

            SectionHeader(stringResource(R.string.set_sec_appearance))
            AppearanceRows(services.theme)
        }
    }
}

private fun roleName(r: String?): String = when (r) {
    "log" -> "Log"
    "cue" -> "Cue"
    "playlist" -> "Playlist"
    "cover" -> "Cover"
    "scan" -> "Scan"
    "booklet" -> "Booklet"
    "other" -> "Other"
    "audio" -> "Audio"
    "tags" -> "Tags"
    "thumb" -> "Thumbnail"
    else -> r ?: ""
}

/** The download folder: its path; Choose… opens Android's folder picker. */
@Composable
private fun DownloadFolderRow(s: NodeSettings, polled: Polled<SettingsAnswer>) {
    val services = LocalAppServices.current
    val api = services.api
    val scope = rememberCoroutineScope()
    var error by remember { mutableStateOf<String?>(null) }
    val dir = polled.value?.downloadDir ?: NodeSettings.textOf(s.value("download_dir"))
    val grants by services.folders.grants.collectAsState()
    val noAccess = remember(grants, dir) { dir.isNotEmpty() && services.folders.needsAccess(dir) }
    val pick = rememberFolderPicker { r ->
        r.onSuccess { path ->
            scope.launch {
                when (val a = setDownloadDir(api, path)) {
                    is io.github.defvs.sazanami.api.ApiResult.Ok -> {
                        error = null
                        polled.reload()
                    }
                    is io.github.defvs.sazanami.api.ApiResult.Failure -> error = a.message
                }
            }
        }.onFailure { error = it.message }
    }
    ListItem(
        supportingContent = {
            Column {
                Text(shownPath(dir))
                // Choose… with the same folder gives the access back.
                if (noAccess) Text(stringResource(R.string.set_no_access), color = MaterialTheme.colorScheme.error)
                ErrorLine(error)
            }
        },
        trailingContent = {
            TextButton(onClick = { pick(dir.ifEmpty { defaultDownloadPath() }) }) { Text(stringResource(R.string.set_choose)) }
        },
    ) { Text(stringResource(R.string.set_folder)) }
}

/** The name template, edited with its placeholders as chips that insert at the cursor. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun NameTemplateRow(s: NodeSettings) {
    val scope = rememberCoroutineScope()
    val key = "download_name"
    val text = NodeSettings.textOf(s.value(key))
    var editing by remember { mutableStateOf(false) }
    val refusal = s.refusal?.takeIf { it.first == key }?.second?.substringBefore(" (")
    ListItem(
        supportingContent = {
            Column {
                Text(text.ifEmpty { stringResource(R.string.set_original_layout) })
                ErrorLine(refusal)
            }
        },
        modifier = Modifier.clickable(enabled = s.value(key) != null) { editing = true },
    ) { Text(stringResource(R.string.set_name_template)) }
    if (editing) {
        var v by remember { mutableStateOf(TextFieldValue(text, TextRange(text.length))) }
        AlertDialog(
            onDismissRequest = { editing = false },
            title = { Text(stringResource(R.string.set_name_template)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = v,
                        onValueChange = { v = it },
                        placeholder = { Text(stringResource(R.string.set_original_layout)) },
                        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        NAME_PLACEHOLDERS.forEach { p ->
                            SuggestionChip(onClick = {
                                val t = v.text.replaceRange(v.selection.min, v.selection.max, p)
                                val at = v.selection.min + p.length
                                v = TextFieldValue(t, TextRange(at))
                            }, label = { Text(p) })
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    editing = false
                    scope.launch { s.set(key, JsonPrimitive(v.text.trim())) }
                }) { Text(stringResource(R.string.set_save)) }
            },
            dismissButton = { TextButton(onClick = { editing = false }) { Text(stringResource(R.string.set_cancel)) } },
        )
    }
}

/** Colours (System, Light, Dark) and the wallpaper's colours (Android 12+): the app's own settings. */
@Composable
private fun AppearanceRows(theme: ThemePrefs) {
    val choice by theme.choice.collectAsStateWithLifecycle()
    var choosing by remember { mutableStateOf(false) }
    val options = listOf(
        ThemeMode.System.name to stringResource(R.string.set_colours_system),
        ThemeMode.Light.name to stringResource(R.string.set_colours_light),
        ThemeMode.Dark.name to stringResource(R.string.set_colours_dark),
    )
    ListItem(
        supportingContent = { Text(options.first { it.first == choice.mode.name }.second) },
        modifier = Modifier.clickable { choosing = true },
    ) { Text(stringResource(R.string.set_colours)) }
    if (ThemePrefs.dynamicAvailable) {
        ListItem(
            trailingContent = { Switch(checked = choice.dynamic, onCheckedChange = null) },
            modifier = Modifier.toggleable(value = choice.dynamic, role = Role.Switch) { theme.setDynamic(it) },
        ) { Text(stringResource(R.string.set_dynamic_colour)) }
    }
    if (choosing) {
        ChoiceDialog(stringResource(R.string.set_colours), options, choice.mode.name, onDismiss = { choosing = false }) {
            choosing = false
            theme.setMode(ThemeMode.valueOf(it))
        }
    }
}
