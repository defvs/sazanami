package io.github.defvs.sazanami.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.core.LocalAppServices
import kotlinx.coroutines.launch

/**
 * "Takes effect after a restart." with a Restart button, under a setting the node runs with an older value of.
 *
 * TODO(plat): the platform's `RestartNote` (same shape) once plat's work is merged; it restarts through the platform,
 * which keeps background sharing and downloads going. This stand-in restarts the node directly.
 */
@Composable
fun PendingRestart(modifier: Modifier = Modifier, onRestarted: () -> Unit = {}) {
    val node = LocalAppServices.current.node
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    Row(
        modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            stringResource(R.string.set_restart_note),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.weight(1f),
        )
        FilledTonalButton(
            onClick = {
                busy = true
                scope.launch {
                    node.restart()
                    node.awaitStarted()
                    busy = false
                    onRestarted()
                }
            },
            enabled = !busy,
        ) {
            if (busy) {
                CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                Spacer(Modifier.width(8.dp))
            }
            Text(stringResource(if (busy) R.string.set_restarting else R.string.set_restart))
        }
    }
}
