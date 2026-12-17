package io.github.defvs.sazanami.library

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.Groups
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.Public
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.PlainTooltip
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TooltipAnchorPosition
import androidx.compose.material3.TooltipBox
import androidx.compose.material3.TooltipDefaults
import androidx.compose.material3.rememberTooltipState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiImage

// The Library's building blocks: covers with their marks, tiles, rows, section headers, credit links.

/** The mark a release shows on its cover: two people for a group's record, else globe / person / padlock. */
fun markIcon(cls: String, groups: List<GroupRef>): ImageVector? = when {
    groups.isNotEmpty() -> Icons.Filled.Groups
    cls == "net" -> Icons.Filled.Public
    cls == "own" -> Icons.Filled.Person
    cls == "unshared" -> Icons.Filled.Lock
    else -> null
}

/** What a mark means: "Rooftop Club · On the network". */
@Composable
fun markWords(cls: String, groups: List<GroupRef>): String {
    val names = groups.mapNotNull { it.name?.takeIf { n -> n.isNotBlank() } }
    return (names + listOf(classWord(cls)).filter { it.isNotEmpty() }).joinToString(" · ")
}

/** A colour for a picture's stand-in, from its name (one of the scheme's containers). */
@Composable
fun standInColors(seed: String): Pair<Color, Color> {
    val c = MaterialTheme.colorScheme
    val all = listOf(
        c.primaryContainer to c.onPrimaryContainer,
        c.secondaryContainer to c.onSecondaryContainer,
        c.tertiaryContainer to c.onTertiaryContainer,
        c.surfaceContainerHighest to c.onSurfaceVariant,
    )
    return all[Math.floorMod(seed.hashCode(), all.size)]
}

/** A small round mark on a cover, with what it means on a long press. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Mark(icon: ImageVector, words: String, size: Dp, modifier: Modifier = Modifier) {
    TooltipBox(
        positionProvider = TooltipDefaults.rememberTooltipPositionProvider(TooltipAnchorPosition.Above),
        tooltip = { PlainTooltip { Text(words) } },
        state = rememberTooltipState(),
        modifier = modifier,
    ) {
        Box(
            Modifier.size(size).clip(CircleShape).background(Color.Black.copy(alpha = 0.55f))
                .semantics { contentDescription = words },
            contentAlignment = Alignment.Center,
        ) {
            Icon(icon, contentDescription = null, tint = Color.White, modifier = Modifier.size(size * 0.66f))
        }
    }
}

/**
 * A release's cover: its thumbnail, else its first letter on a stand-in colour; dimmed for a release here no one
 * signed; its mark at the top right unless [mark] is false.
 */
@Composable
fun Cover(
    thumb: String?,
    title: String,
    cls: String,
    groups: List<GroupRef>,
    modifier: Modifier = Modifier,
    mark: Boolean = true,
    markSize: Dp = 22.dp,
    corner: Dp = 8.dp,
    letterSize: Int = 40,
) {
    Box(modifier.aspectRatio(1f)) {
        val dim = if (cls == "local") Modifier.alpha(0.5f) else Modifier
        Box(Modifier.fillMaxSize().clip(RoundedCornerShape(corner)).then(dim)) {
            val (bg, fg) = standInColors(title)
            Box(Modifier.fillMaxSize().background(bg), contentAlignment = Alignment.Center) {
                Text(title.trim().take(1).uppercase(), color = fg, fontSize = letterSize.sp)
            }
            if (thumb != null) {
                AsyncImage(
                    model = ApiImage(thumb),
                    contentDescription = null,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier.fillMaxSize(),
                )
            }
        }
        if (mark) {
            markIcon(cls, groups)?.let { icon ->
                Mark(icon, markWords(cls, groups), markSize, Modifier.align(Alignment.TopEnd).padding(5.dp))
            }
        }
    }
}

/** A person's picture: their avatar, else their initials on a stand-in colour; a group mark when [groupMark]. */
@Composable
fun Avatar(avatar: String?, name: String?, key: String, size: Dp, modifier: Modifier = Modifier, groupMark: Boolean = false) {
    Box(modifier.size(size)) {
        val (bg, fg) = standInColors(name ?: key)
        Box(Modifier.fillMaxSize().clip(CircleShape).background(bg), contentAlignment = Alignment.Center) {
            Text(LibFmt.initials(name, key), color = fg, fontSize = (size.value * 0.38f).sp)
            if (avatar != null) {
                AsyncImage(
                    model = ApiImage(avatar),
                    contentDescription = null,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier.fillMaxSize(),
                )
            }
        }
        if (groupMark) {
            Box(
                Modifier.align(Alignment.BottomEnd).size(size * 0.32f).clip(CircleShape)
                    .background(Color.Black.copy(alpha = 0.55f)),
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Filled.Groups, null, tint = Color.White, modifier = Modifier.size(size * 0.22f))
            }
        }
    }
}

/** A user's avatar from their row. */
@Composable
fun UserAvatar(u: UserRow, size: Dp, modifier: Modifier = Modifier, groupMark: Boolean = false) =
    Avatar(u.avatar, u.name, u.key, size, modifier, groupMark && u.groups.isNotEmpty())

/** An artist's picture: up to four covers of their releases, else their initials on a stand-in colour. */
@Composable
fun ArtistPicture(name: String, covers: List<String>, modifier: Modifier = Modifier, corner: Dp = 12.dp) {
    Box(modifier.aspectRatio(1f).clip(RoundedCornerShape(corner))) {
        val (bg, fg) = standInColors(name)
        when {
            covers.isEmpty() -> Box(Modifier.fillMaxSize().background(bg), contentAlignment = Alignment.Center) {
                Text(LibFmt.initials(name, null), color = fg, fontSize = 32.sp)
            }
            covers.size < 4 -> AsyncImage(
                model = ApiImage(covers[0]),
                contentDescription = null,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize().background(bg),
            )
            else -> Column(Modifier.fillMaxSize()) {
                for (row in 0..1) {
                    Row(Modifier.weight(1f)) {
                        for (col in 0..1) {
                            AsyncImage(
                                model = ApiImage(covers[row * 2 + col]),
                                contentDescription = null,
                                contentScale = ContentScale.Crop,
                                modifier = Modifier.weight(1f).fillMaxSize().background(bg),
                            )
                        }
                    }
                }
            }
        }
    }
}

/** A release tile: cover, title, "Artist · Year". */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun ReleaseTile(r: ReleaseRow, onClick: () -> Unit, onLongClick: () -> Unit, modifier: Modifier = Modifier, selected: Boolean = false) {
    Column(
        modifier.clip(RoundedCornerShape(10.dp))
            .then(if (selected) Modifier.background(MaterialTheme.colorScheme.secondaryContainer) else Modifier)
            .combinedClickable(onClick = onClick, onLongClick = onLongClick, onLongClickLabel = stringResource(R.string.lib_menu))
            .padding(4.dp),
    ) {
        Cover(r.thumb, r.title, r.cls, r.groups, Modifier.fillMaxWidth())
        Text(
            r.title,
            style = MaterialTheme.typography.bodyMedium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(top = 6.dp),
        )
        Text(
            listOfNotNull(r.artist.ifEmpty { null }, r.year?.toString()).joinToString(" · "),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** A user tile: avatar, name, how the node knows them. */
@Composable
fun UserTile(u: UserRow, mainKey: String, onClick: () -> Unit, modifier: Modifier = Modifier, size: Dp = 72.dp, selected: Boolean = false) {
    Column(
        modifier.width(size + 20.dp).clip(RoundedCornerShape(10.dp))
            .then(if (selected) Modifier.background(MaterialTheme.colorScheme.secondaryContainer) else Modifier)
            .combinedClickable(onClick = onClick)
            .padding(vertical = 4.dp, horizontal = 2.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        UserAvatar(u, size, groupMark = true)
        Text(
            LibFmt.userName(u),
            style = MaterialTheme.typography.bodyMedium,
            fontFamily = if (LibFmt.unnamed(u)) FontFamily.Monospace else null,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(top = 6.dp),
        )
        Text(
            userClassWord(u, mainKey),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** An artist tile: picture, name, "3 releases". */
@Composable
fun ArtistTile(a: ArtistRow, onClick: () -> Unit, modifier: Modifier = Modifier, selected: Boolean = false) {
    Column(
        modifier.clip(RoundedCornerShape(10.dp))
            .then(if (selected) Modifier.background(MaterialTheme.colorScheme.secondaryContainer) else Modifier)
            .combinedClickable(onClick = onClick)
            .padding(4.dp),
    ) {
        ArtistPicture(a.name, a.covers, Modifier.fillMaxWidth())
        Text(
            a.name,
            style = MaterialTheme.typography.bodyMedium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(top = 6.dp),
        )
        Text(
            artistFacts(a),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** How links look in a line of text. */
@Composable
fun linkStyles(): TextLinkStyles = TextLinkStyles(SpanStyle(color = MaterialTheme.colorScheme.primary))

/** A credit with each artist the node found in it as a link. */
@Composable
fun creditText(credit: String, credits: List<String>, onArtist: (String) -> Unit): AnnotatedString {
    val link = linkStyles()
    val names = credits.ifEmpty { listOf(credit).filter { it.isNotBlank() } }
    return buildAnnotatedString {
        for ((text, name) in LibFmt.creditParts(credit, names)) {
            if (name == null) {
                append(text)
            } else {
                withLink(LinkAnnotation.Clickable("artist:$name", link) { onArtist(name) }) { append(text) }
            }
        }
    }
}

/**
 * Keeps taps here from the links in the line below: Compose widens a link's touch area to 48 dp, over the lower half
 * of a row's title, and a direct hit on another element wins over that. The tap still reaches the row.
 */
private fun Modifier.aboveLinks(): Modifier = pointerInput(Unit) {}

/** A link inside a line of text. */
fun AnnotatedString.Builder.appendLink(text: String, tag: String, style: TextLinkStyles, onClick: () -> Unit) {
    withLink(LinkAnnotation.Clickable(tag, style) { onClick() }) { append(text) }
}

/**
 * A track row. In a list: mark, cover, title, "Artist · Release · Year" (links), length. On its release's page
 * ([number] set): its number, title, its artist when it differs from the release's, length. In picking mode
 * ([picked] not null) a tap toggles it; a track held here has no box (as on the desktop).
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun TrackItem(
    t: TrackRow,
    onClick: () -> Unit,
    onLongClick: () -> Unit,
    onArtist: (String) -> Unit,
    onRelease: () -> Unit,
    modifier: Modifier = Modifier,
    number: String? = null,
    showArtist: Boolean = true,
    picked: Boolean? = null,
    playing: Boolean = false,
) {
    val mark = markIcon(t.cls, t.groups)
    val pickable = picked != null && !t.held
    ListItem(
        modifier = modifier.combinedClickable(
            onClick = onClick,
            onLongClick = onLongClick,
            onLongClickLabel = stringResource(R.string.lib_menu),
        ),
        colors = if (picked == true) {
            ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.secondaryContainer)
        } else {
            ListItemDefaults.colors()
        },
        leadingContent = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (picked != null) {
                    if (pickable) Checkbox(checked = picked, onCheckedChange = { onClick() })
                    else Spacer(Modifier.width(48.dp))
                }
                if (number != null) {
                    Box(Modifier.width(32.dp), contentAlignment = Alignment.Center) {
                        if (playing) {
                            Icon(Icons.AutoMirrored.Filled.VolumeUp, null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(18.dp))
                        } else {
                            Text(number, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                } else {
                    Box(Modifier.width(20.dp), contentAlignment = Alignment.Center) {
                        if (mark != null) {
                            Icon(mark, markWords(t.cls, t.groups), tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                        }
                    }
                    Spacer(Modifier.width(8.dp))
                    Cover(t.thumb, t.release.title, t.cls, t.groups, Modifier.size(44.dp), mark = false, corner = 4.dp, letterSize = 18)
                }
            }
        },
        headlineContent = {
            Text(
                t.title ?: "",
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                color = if (playing) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                modifier = Modifier.fillMaxWidth().aboveLinks(),
            )
        },
        supportingContent = if (number != null && !showArtist) {
            null
        } else {
            {
                val line = if (number != null) {
                    creditText(t.artist, t.credits, onArtist)
                } else {
                    val a = creditText(t.artist, t.credits, onArtist)
                    val style = linkStyles()
                    buildAnnotatedString {
                        append(a)
                        if (t.release.title.isNotEmpty()) {
                            append(" · ")
                            appendLink(t.release.title, "release:${t.release.id}", style, onRelease)
                        }
                        t.release.year?.let { append(" · $it") }
                    }
                }
                Text(line, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        },
        trailingContent = { Text(LibFmt.length(t.seconds), style = MaterialTheme.typography.bodySmall) },
    )
}

/** A section's title with its count, and Show all when there is more. */
@Composable
fun SectionHeader(title: String, count: Int?, onShowAll: (() -> Unit)?, modifier: Modifier = Modifier) {
    Row(
        modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp, top = 16.dp, bottom = 4.dp).height(40.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(title, style = MaterialTheme.typography.titleMedium)
        if (count != null) {
            Text(
                LibFmt.count(count.toLong()),
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Spacer(Modifier.weight(1f))
        if (onShowAll != null) {
            TextButton(onClick = onShowAll) {
                Text(stringResource(R.string.lib_show_all))
                Spacer(Modifier.width(4.dp))
                Icon(Icons.AutoMirrored.Filled.ArrowForward, null, modifier = Modifier.size(18.dp))
            }
        }
    }
}

/** A plain message in a list (Nothing found., an error). */
@Composable
fun ListMessage(text: String, modifier: Modifier = Modifier, error: Boolean = false) {
    Text(
        text,
        style = MaterialTheme.typography.bodyLarge,
        color = if (error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 24.dp),
    )
}

/** A rounded tonal box for a warning or a note under a header. */
@Composable
fun WarnBox(text: String, modifier: Modifier = Modifier) {
    Surface(
        color = MaterialTheme.colorScheme.errorContainer,
        contentColor = MaterialTheme.colorScheme.onErrorContainer,
        shape = RoundedCornerShape(12.dp),
        modifier = modifier,
    ) {
        Text(text, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp))
    }
}
