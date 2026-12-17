package io.github.defvs.sazanami.player

import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import kotlinx.coroutines.launch
import kotlin.coroutines.cancellation.CancellationException

/**
 * The full-screen player ([Route.Player] on top of the stack), drawn over the shell so that the screen, the
 * navigation bar and the mini player under it stay as they are: it slides up from the bottom when [open] and back
 * down when closed. Dragged down it follows the finger, and closes past a quarter of its height or on a fling;
 * dragged up it opens the queue. A predictive Back gesture lowers it while the gesture lasts.
 */
@Composable
fun PlayerSheet(open: Boolean, nav: Navigator) {
    val scope = rememberCoroutineScope()
    val density = LocalDensity.current
    // How far down the sheet is, from 0 (open) to 1 (under the screen); the finger's pull is added on top.
    val down = remember { Animatable(if (open) 0f else 1f) }
    var pulled by remember { mutableFloatStateOf(0f) }
    var pushedUp by remember { mutableFloatStateOf(0f) }
    var height by remember { mutableIntStateOf(0) }
    val queue = rememberSaveable { mutableStateOf(false) }

    LaunchedEffect(open) {
        if (open) {
            queue.value = false
            down.animateTo(0f, tween(OPEN_MS, easing = EMPHASIZED_DECELERATE))
        } else {
            down.animateTo(1f, tween(CLOSE_MS, easing = EMPHASIZED_ACCELERATE))
        }
    }

    PredictiveBackHandler(enabled = open) { progress ->
        try {
            progress.collect { e -> down.snapTo(e.progress * BACK_PEEK) }
            if (nav.top == Route.Player) nav.back()
        } catch (e: CancellationException) {
            scope.launch { down.animateTo(0f, spring()) }
            throw e
        }
    }

    if (!open && down.value >= 1f) return
    val drag = rememberDraggableState { delta ->
        val next = pulled + delta
        if (next < 0f) {
            pushedUp -= next
            pulled = 0f
        } else {
            pulled = next
        }
    }
    Box(
        Modifier
            .fillMaxSize()
            .onSizeChanged { height = it.height }
            .graphicsLayer { translationY = down.value * size.height + pulled }
            .draggable(
                drag,
                Orientation.Vertical,
                enabled = open,
                onDragStarted = { pushedUp = 0f },
                onDragStopped = { velocity ->
                    val fling = with(density) { FLING.toPx() }
                    val h = height.toFloat().coerceAtLeast(1f)
                    if (pulled > 0f) {
                        val close = pulled > h * CLOSE_AT || velocity > fling
                        down.snapTo((pulled / h).coerceAtMost(1f))
                        pulled = 0f
                        if (close && nav.top == Route.Player) nav.back() else down.animateTo(0f, spring())
                    } else if (pushedUp > with(density) { QUEUE_AT.toPx() } || velocity < -fling) {
                        queue.value = true
                    }
                    pushedUp = 0f
                },
            ),
    ) {
        PlayerScreen(nav, queue)
    }
}

private const val OPEN_MS = 400
private const val CLOSE_MS = 250

/** How far down a predictive Back gesture lowers the player, at its end (a fraction of its height). */
private const val BACK_PEEK = 0.15f

/** Pulled down past this fraction of its height, the player closes when let go. */
private const val CLOSE_AT = 0.25f

/** A drag faster than this (per second) closes the player (down) or opens the queue (up). */
private val FLING = 600.dp

/** Pushed up this far, the queue opens. */
private val QUEUE_AT = 64.dp

private val EMPHASIZED_DECELERATE = CubicBezierEasing(0.05f, 0.7f, 0.1f, 1f)
private val EMPHASIZED_ACCELERATE = CubicBezierEasing(0.3f, 0f, 0.8f, 0.15f)
