package io.github.defvs.sazanami.downloads

/**
 * The Downloads tab's rows, as the desktop builds them (crates/szn-app/src/transfers.rs): every download job, every
 * orphaned download and every upload, with the filter each belongs to and the sorts. Pure, so tested on the JVM.
 */
data class TransferRow(
    /** `d:<job>`, `o:<download>` or `u:<upload>`: unique and stable across refreshes. */
    val key: String,
    val job: Job? = null,
    val upload: Upload? = null,
) {
    val isUpload: Boolean get() = upload != null
    val isOrphan: Boolean get() = job != null && job.id == null

    /** The state as the node sends it. */
    val state: String get() = job?.state ?: upload?.state.orEmpty()

    /** The release's title (an upload without a record: empty). */
    val title: String get() = job?.title ?: upload?.release?.title.orEmpty()

    /** The version (release id) to open, when known. */
    val release: String? get() = (job?.version ?: upload?.version)?.takeIf { it.isNotBlank() }

    val size: Long? get() = job?.size ?: upload?.size

    /** Progress 0..1 of a download; null for an upload. */
    val fraction: Double?
        get() {
            val j = job ?: return null
            return when {
                j.state == "done" || j.state == "rebuilding" -> 1.0
                j.bytesTotal > 0 -> (j.bytesDone.toDouble() / j.bytesTotal).coerceIn(0.0, 1.0)
                else -> 0.0
            }
        }

    /** Bytes received now, only while running. */
    val down: Double get() = if (job?.state == "running") job.downRate else 0.0

    val up: Double get() = job?.upRate ?: upload?.upRate ?: 0.0

    val sent: Long get() = job?.uploaded ?: upload?.sent ?: 0

    val peers: Int get() = job?.peers ?: upload?.peers?.size ?: 0

    val eta: Double? get() = if (job?.state == "running") job.etaSecs else null

    val added: Long get() = job?.addedMs ?: upload?.startedMs ?: 0

    val filter: TransferFilter
        get() = when {
            isUpload -> TransferFilter.Uploading
            else -> when (state) {
                "paused" -> TransferFilter.Paused
                "done" -> TransferFilter.Done
                "failed" -> TransferFilter.Failed
                "cancelled" -> TransferFilter.Cancelled
                else -> TransferFilter.Downloading
            }
        }

    /** The order of the states when sorting by state. */
    val stateRank: Int
        get() = when {
            isUpload -> if (state == "uploading") 6 else 7
            else -> when (state) {
                "running", "orphaned" -> 0
                "rebuilding" -> 1
                "paused" -> 2
                "done" -> 3
                "failed" -> 4
                "cancelled" -> 5
                else -> 8
            }
        }

    val canPause: Boolean get() = !isUpload && !isOrphan && state == "running"
    val canResume: Boolean get() = !isUpload && !isOrphan && state == "paused"
    val canCancel: Boolean get() = !isUpload && !isOrphan && state in setOf("running", "paused", "rebuilding")

    /** The folder the files went to, for a finished download. */
    val openable: String?
        get() = (job?.output?.takeIf { it.isNotBlank() } ?: job?.outDir)?.takeIf { state == "done" && it.isNotBlank() }

    /** Done, failed or cancelled: what Clear finished drops. */
    val finished: Boolean get() = !isUpload && state in setOf("done", "failed", "cancelled")

    companion object {
        fun of(job: Job) = TransferRow(if (job.id != null) "d:${job.id}" else "o:${job.download ?: 0}", job = job)
        fun of(upload: Upload) = TransferRow("u:${upload.id}", upload = upload)

        /** Every row: downloads then uploads, as the node lists them. */
        fun all(downloads: List<Job>, uploads: List<Upload>): List<TransferRow> =
            downloads.map(::of) + uploads.map(::of)
    }
}

/** The state filters, in the order the chips show them. */
enum class TransferFilter { All, Downloading, Paused, Done, Failed, Cancelled, Uploading }

/** The sorts the list offers (the desktop's columns that make sense in a list). */
enum class TransferSort { Added, Name, Size, Progress, State, Down, Up }

object Transfers {
    /** Rows per filter (All counts everything). */
    fun counts(rows: List<TransferRow>): Map<TransferFilter, Int> {
        val n = TransferFilter.entries.associateWith { 0 }.toMutableMap()
        for (r in rows) {
            n[TransferFilter.All] = n.getValue(TransferFilter.All) + 1
            n[r.filter] = n.getValue(r.filter) + 1
        }
        return n
    }

    /**
     * The rows of [filter] sorted by [sort] ([descending] for newest, largest, most first); rows without a value
     * last either way, ties newest first.
     */
    fun view(
        rows: List<TransferRow>,
        filter: TransferFilter,
        sort: TransferSort = TransferSort.Added,
        descending: Boolean = true,
    ): List<TransferRow> {
        fun value(r: TransferRow): Comparable<*>? = when (sort) {
            TransferSort.Added -> r.added.toDouble()
            TransferSort.Name -> r.title.lowercase()
            TransferSort.Size -> r.size?.toDouble()
            TransferSort.Progress -> r.fraction
            TransferSort.State -> r.stateRank.toDouble()
            TransferSort.Down -> r.down
            TransferSort.Up -> r.up
        }
        val by = Comparator<TransferRow> { a, b ->
            val x = value(a)
            val y = value(b)
            when {
                x == null && y == null -> 0
                x == null -> 1
                y == null -> -1
                else -> {
                    @Suppress("UNCHECKED_CAST")
                    val c = (x as Comparable<Any>).compareTo(y)
                    if (descending) -c else c
                }
            }
        }.thenByDescending { it.added }.thenBy { it.key }
        return rows.filter { filter == TransferFilter.All || it.filter == filter }.sortedWith(by)
    }
}
