package com.flashfind.android.data

import java.util.Calendar

/**
 * Pure-offline search, category filtering, time bucketing & sorting engine.
 * Default behavior: strictly newest modified files first (MODIFIED_DESC) so newly
 * saved files immediately appear at the very top on app launch.
 */
object SearchEngine {

    fun search(
        allFiles: List<FileItem>,
        query: String,
        category: FileCategory,
        sortOrder: SortOrder,
        hideNoise: Boolean,
        folderScopePath: String? = null,
        nowMs: Long = System.currentTimeMillis(),
        pinyin: PinyinEngine
    ): List<SearchHit> {
        val trimmed = query.trim()
        val tokens = if (trimmed.isEmpty()) emptyList() else trimmed.lowercase().split(Regex("\\s+")).filter { it.isNotEmpty() }
        val todayStartMs = startOfDayMs(nowMs)

        val hits = ArrayList<SearchHit>(256)

        for (item in allFiles) {
            if (hideNoise && item.isNoise && tokens.isEmpty()) continue
            if (folderScopePath != null && item.parentPath != folderScopePath) continue

            // Quick filter chip check
            val categoryOk = when (category) {
                FileCategory.ALL -> true
                FileCategory.TODAY -> item.modifiedMs >= todayStartMs
                FileCategory.DOWNLOAD -> item.isDownloadDir
                else -> item.category == category
            }
            if (!categoryOk) continue

            if (tokens.isEmpty()) {
                hits.add(SearchHit(item = item, score = 0, matchIndices = IntArray(0)))
                continue
            }

            // Multi-token AND match (filename + pinyin + extension + friendly source badge)
            var totalScore = 0
            val idxAccum = ArrayList<Int>(8)
            var matchedAll = true
            for (tok in tokens) {
                val m = pinyin.match(item.name, tok, item.hasCjk)
                if (m != null) {
                    totalScore += m.score
                    for (i in m.indices) idxAccum.add(i)
                } else if (item.relativePath.lowercase().contains(tok) || (item.sourceBadge != null && item.sourceBadge.contains(tok))) {
                    totalScore += 160
                } else {
                    matchedAll = false
                    break
                }
            }
            if (!matchedAll) continue

            // Mild recency tie-breaker in relevance mode so recent matching files rise naturally
            val ageHours = ((nowMs - item.modifiedMs).coerceAtLeast(0L)) / 3_600_000L
            if (ageHours < 24) totalScore += 60
            else if (ageHours < 24 * 7) totalScore += 30
            if (item.isNoise) totalScore -= 240

            idxAccum.sort()
            hits.add(SearchHit(item = item, score = totalScore, matchIndices = idxAccum.distinct().toIntArray()))
        }

        // Sorting: default MODIFIED_DESC keeps newly saved files first!
        when (sortOrder) {
            SortOrder.MODIFIED_DESC -> hits.sortByDescending { it.item.modifiedMs }
            SortOrder.RELEVANCE -> {
                if (tokens.isEmpty()) {
                    hits.sortByDescending { it.item.modifiedMs }
                } else {
                    hits.sortWith(
                        compareByDescending<SearchHit> { it.score }
                            .thenByDescending { it.item.modifiedMs }
                    )
                }
            }
            SortOrder.SIZE_DESC -> hits.sortWith(
                compareByDescending<SearchHit> { it.item.sizeBytes }
                    .thenByDescending { it.item.modifiedMs }
            )
            SortOrder.NAME_ASC -> hits.sortBy { it.item.name.lowercase() }
        }

        return hits
    }

    fun bucketFor(modifiedMs: Long, nowMs: Long = System.currentTimeMillis()): TimeBucket {
        val todayStart = startOfDayMs(nowMs)
        val yesterdayStart = todayStart - 86_400_000L
        val weekStart = todayStart - 7L * 86_400_000L
        return when {
            modifiedMs >= todayStart -> TimeBucket.TODAY
            modifiedMs >= yesterdayStart -> TimeBucket.YESTERDAY
            modifiedMs >= weekStart -> TimeBucket.THIS_WEEK
            else -> TimeBucket.EARLIER
        }
    }

    fun startOfDayMs(nowMs: Long): Long {
        val cal = Calendar.getInstance()
        cal.timeInMillis = nowMs
        cal.set(Calendar.HOUR_OF_DAY, 0)
        cal.set(Calendar.MINUTE, 0)
        cal.set(Calendar.SECOND, 0)
        cal.set(Calendar.MILLISECOND, 0)
        return cal.timeInMillis
    }
}
