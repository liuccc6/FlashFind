package com.flashfind.android.data

import java.util.Calendar

/**
 * Pure-offline search, category filtering, time bucketing, sorting, and optional
 * Everything/Listary-compatible advanced syntax engine:
 * - Boolean AND (space) & OR (`|` / `OR`)
 * - Quoted exact phrases (`"工作 总结"`)
 * - Wildcards `*` / `?` (`2026*.pdf`)
 * - Regex (`regex:^2026.*\.(pdf|docx)$` or `re:...`)
 * - Filters: `ext:pdf;docx`, `dm:today|yesterday|7d|30d|YYYY-MM`, `size:>10mb|<500kb|1mb..50mb|empty`,
 *   `path:weixin`, `exact:README.md`, `!排除词`
 */
object SearchEngine {

    private sealed interface NameMatcher {
        data class Normal(val termLower: String) : NameMatcher
        data class ExactPhrase(val phraseLower: String) : NameMatcher
        data class ExactFilename(val nameLower: String) : NameMatcher
        data class RegexMatch(val regex: Regex) : NameMatcher
    }

    private sealed interface SizeCond {
        data class Gt(val bytes: Long) : SizeCond
        data class Lt(val bytes: Long) : SizeCond
        data class Between(val lo: Long, val hi: Long) : SizeCond
        data object Empty : SizeCond
    }

    private data class Branch(
        val matchers: MutableList<NameMatcher> = ArrayList(),
        val pathTerms: MutableList<String> = ArrayList(),
        val excludes: MutableList<String> = ArrayList(),
        val extensions: MutableList<String> = ArrayList(),
        var minTimeMs: Long? = null,
        var maxTimeMs: Long? = null,
        var sizeCond: SizeCond? = null
    ) {
        fun isEmpty(): Boolean =
            matchers.isEmpty() && pathTerms.isEmpty() && excludes.isEmpty() &&
                extensions.isEmpty() && minTimeMs == null && maxTimeMs == null && sizeCond == null
    }

    fun search(
        allFiles: List<FileItem>,
        query: String,
        category: FileCategory,
        sortOrder: SortOrder,
        hideNoise: Boolean,
        folderScopePath: String? = null,
        advancedSyntax: Boolean = true,
        nowMs: Long = System.currentTimeMillis(),
        pinyin: PinyinEngine
    ): List<SearchHit> {
        val trimmed = query.trim()
        val todayStartMs = startOfDayMs(nowMs)
        val branches = if (trimmed.isEmpty()) emptyList() else parseBranches(trimmed, advancedSyntax, nowMs)
        val hasQuery = branches.isNotEmpty()

        val hits = ArrayList<SearchHit>(256)

        for (item in allFiles) {
            if (hideNoise && item.isNoise && !hasQuery) continue
            if (folderScopePath != null && item.parentPath != folderScopePath) continue

            val categoryOk = when (category) {
                FileCategory.ALL -> true
                FileCategory.TODAY -> item.modifiedMs >= todayStartMs
                FileCategory.DOWNLOAD -> item.isDownloadDir
                else -> item.category == category
            }
            if (!categoryOk) continue

            if (!hasQuery) {
                hits.add(SearchHit(item = item, score = 0, matchIndices = IntArray(0)))
                continue
            }

            var bestScore = Int.MIN_VALUE
            var bestIndices: IntArray? = null
            for (b in branches) {
                val res = evalBranch(item, b, pinyin)
                if (res != null && res.first > bestScore) {
                    bestScore = res.first
                    bestIndices = res.second
                }
            }
            if (bestIndices == null) continue

            val ageHours = ((nowMs - item.modifiedMs).coerceAtLeast(0L)) / 3_600_000L
            if (ageHours < 24) bestScore += 60
            else if (ageHours < 24 * 7) bestScore += 30
            if (item.isNoise) bestScore -= 240

            hits.add(SearchHit(item = item, score = bestScore, matchIndices = bestIndices))
        }

        when (sortOrder) {
            SortOrder.MODIFIED_DESC -> hits.sortByDescending { it.item.modifiedMs }
            SortOrder.RELEVANCE -> {
                if (!hasQuery) {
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

    private fun evalBranch(item: FileItem, b: Branch, pinyin: PinyinEngine): Pair<Int, IntArray>? {
        if (b.minTimeMs != null && item.modifiedMs < b.minTimeMs!!) return null
        if (b.maxTimeMs != null && item.modifiedMs > b.maxTimeMs!!) return null

        b.sizeCond?.let { sc ->
            val sz = item.sizeBytes
            when (sc) {
                is SizeCond.Gt -> if (sz < sc.bytes) return null
                is SizeCond.Lt -> if (sz > sc.bytes) return null
                is SizeCond.Between -> if (sz < sc.lo || sz > sc.hi) return null
                SizeCond.Empty -> if (sz != 0L) return null
            }
        }

        if (b.extensions.isNotEmpty() && item.extension !in b.extensions) return null

        val relLower = item.relativePath.lowercase()
        if (b.excludes.any { relLower.contains(it) }) return null
        for (pt in b.pathTerms) {
            val badgeHit = item.sourceBadge?.lowercase()?.contains(pt) == true
            if (!relLower.contains(pt) && !badgeHit) return null
        }

        var score = 0
        val idxAccum = ArrayList<Int>(8)
        val nameLower = item.name.lowercase()

        for (m in b.matchers) {
            when (m) {
                is NameMatcher.Normal -> {
                    val py = pinyin.match(item.name, m.termLower, item.hasCjk)
                    if (py != null) {
                        score += py.score
                        for (i in py.indices) idxAccum.add(i)
                    } else if (relLower.contains(m.termLower) || (item.sourceBadge != null && item.sourceBadge.contains(m.termLower, ignoreCase = true))) {
                        score += 160
                    } else {
                        return null
                    }
                }
                is NameMatcher.ExactPhrase -> {
                    val pos = nameLower.indexOf(m.phraseLower)
                    if (pos < 0) return null
                    score += 620
                    for (k in pos until (pos + m.phraseLower.length)) idxAccum.add(k)
                }
                is NameMatcher.ExactFilename -> {
                    if (nameLower != m.nameLower) return null
                    score += 900
                    for (k in item.name.indices) idxAccum.add(k)
                }
                is NameMatcher.RegexMatch -> {
                    val found = m.regex.find(item.name) ?: return null
                    score += 600
                    for (k in found.range) idxAccum.add(k)
                }
            }
        }

        if (idxAccum.size > 1) {
            idxAccum.sort()
        }
        return score to idxAccum.distinct().toIntArray()
    }

    private fun parseBranches(input: String, advanced: Boolean, nowMs: Long): List<Branch> {
        if (!advanced) {
            val b = Branch()
            for (tok in input.split(Regex("\\s+"))) {
                val t = tok.trim().lowercase()
                if (t.isNotEmpty()) b.matchers.add(NameMatcher.Normal(t))
            }
            return if (b.isEmpty()) emptyList() else listOf(b)
        }

        val rawBranches = splitOrBranches(input)
        val out = ArrayList<Branch>(rawBranches.size)
        for (rb in rawBranches) {
            val b = parseSingleBranch(rb, nowMs)
            if (!b.isEmpty()) out.add(b)
        }
        return out
    }

    private fun splitOrBranches(input: String): List<String> {
        val low = input.lowercase()
        if (low.startsWith("regex:") || low.startsWith("re:")) return listOf(input)
        val out = ArrayList<String>()
        val cur = StringBuilder()
        var inQuotes = false
        var inRegex = false
        var i = 0
        while (i < input.length) {
            val ch = input[i]
            if (ch == '"') {
                inQuotes = !inQuotes
                cur.append(ch)
                i++
                continue
            }
            if (!inQuotes) {
                if (ch.isWhitespace()) {
                    inRegex = false
                    if (i + 3 < input.length && input[i + 1] == 'O' && input[i + 2] == 'R' && input[i + 3].isWhitespace()) {
                        val s = cur.toString().trim()
                        if (s.isNotEmpty()) out.add(s)
                        cur.clear()
                        i += 3
                        continue
                    }
                } else if (cur.isEmpty() || cur.last().isWhitespace()) {
                    val rem = input.substring(i, (i + 6).coerceAtMost(input.length)).lowercase()
                    if (rem.startsWith("regex:") || rem.startsWith("re:")) inRegex = true
                }
                if (ch == '|' && !inRegex) {
                    val s = cur.toString().trim()
                    if (s.isNotEmpty()) out.add(s)
                    cur.clear()
                    i++
                    continue
                }
            }
            cur.append(ch)
            i++
        }
        val tail = cur.toString().trim()
        if (tail.isNotEmpty()) out.add(tail)
        return out.ifEmpty { listOf(input) }
    }

    private fun tokenizePreservingQuotes(s: String): List<Pair<String, Boolean>> {
        val out = ArrayList<Pair<String, Boolean>>()
        val cur = StringBuilder()
        var inQuotes = false
        var quoted = false
        for (ch in s) {
            when {
                ch == '"' -> {
                    if (inQuotes) {
                        if (cur.isNotEmpty()) {
                            out.add(cur.toString() to true)
                            cur.clear()
                        }
                        inQuotes = false
                        quoted = false
                    } else {
                        if (cur.isNotEmpty()) {
                            out.add(cur.toString() to false)
                            cur.clear()
                        }
                        inQuotes = true
                        quoted = true
                    }
                }
                ch.isWhitespace() && !inQuotes -> {
                    if (cur.isNotEmpty()) {
                        out.add(cur.toString() to quoted)
                        cur.clear()
                        quoted = false
                    }
                }
                else -> cur.append(ch)
            }
        }
        if (cur.isNotEmpty()) out.add(cur.toString() to quoted)
        return out
    }

    private fun parseSingleBranch(input: String, nowMs: Long): Branch {
        val b = Branch()
        for ((rawTok, isQuoted) in tokenizePreservingQuotes(input)) {
            val tok = rawTok.trim()
            if (tok.isEmpty()) continue
            val lower = tok.lowercase()

            if (isQuoted) {
                b.matchers.add(NameMatcher.ExactPhrase(lower))
                continue
            }
            if (lower.startsWith("!")) {
                val ex = lower.removePrefix("!").trimStart('*')
                if (ex.isNotEmpty()) b.excludes.add(ex)
                continue
            }
            if (lower.startsWith("regex:") || lower.startsWith("re:")) {
                val pat = tok.substringAfter(':')
                if (pat.isNotEmpty()) {
                    try {
                        b.matchers.add(NameMatcher.RegexMatch(Regex(pat, RegexOption.IGNORE_CASE)))
                    } catch (_: Throwable) {
                    }
                }
                continue
            }
            if (lower.startsWith("exact:") || lower.startsWith("wfn:")) {
                val ex = lower.substringAfter(':')
                if (ex.isNotEmpty()) b.matchers.add(NameMatcher.ExactFilename(ex))
                continue
            }
            if (lower.startsWith("path:")) {
                val p = lower.removePrefix("path:").replace('\\', '/')
                if (p.isNotEmpty()) b.pathTerms.add(p)
                continue
            }
            if (lower.startsWith("ext:")) {
                lower.removePrefix("ext:").split(';', ',').forEach { e ->
                    val clean = e.trim().trimStart('.')
                    if (clean.isNotEmpty()) b.extensions.add(clean)
                }
                continue
            }
            if (lower.startsWith("dm:")) {
                applyTimeFilter(b, lower.removePrefix("dm:"), nowMs)
                continue
            }
            if (lower.startsWith("size:")) {
                parseSizeCond(lower.removePrefix("size:"))?.let { b.sizeCond = it }
                continue
            }
            if (lower.startsWith("*.") && !lower.substring(2).contains('*') && !lower.substring(2).contains('?')) {
                val ext = lower.substring(2)
                if (ext.isNotEmpty()) {
                    b.extensions.add(ext)
                    continue
                }
            }
            if (lower.contains('*') || lower.contains('?')) {
                val rx = globToRegex(lower)
                if (rx != null) {
                    b.matchers.add(NameMatcher.RegexMatch(rx))
                    continue
                }
            }
            b.matchers.add(NameMatcher.Normal(lower))
        }
        return b
    }

    private fun globToRegex(glob: String): Regex? {
        val sb = StringBuilder("^")
        for (ch in glob) {
            when (ch) {
                '*' -> sb.append(".*")
                '?' -> sb.append('.')
                else -> sb.append(Regex.escape(ch.toString()))
            }
        }
        sb.append('$')
        return try {
            Regex(sb.toString(), RegexOption.IGNORE_CASE)
        } catch (_: Throwable) {
            null
        }
    }

    private fun applyTimeFilter(b: Branch, rest: String, nowMs: Long) {
        val today = startOfDayMs(nowMs)
        when (rest) {
            "today", "1d", "今天" -> b.minTimeMs = today
            "yesterday", "昨天" -> {
                b.minTimeMs = today - 86_400_000L
                b.maxTimeMs = today - 1L
            }
            "thisweek", "week", "7d" -> b.minTimeMs = nowMs - 7L * 86_400_000L
            "thismonth", "month", "30d" -> b.minTimeMs = nowMs - 30L * 86_400_000L
            else -> {
                if (rest.endsWith("d")) {
                    val d = rest.removeSuffix("d").toLongOrNull()
                    if (d != null && d > 0) b.minTimeMs = nowMs - d * 86_400_000L
                }
            }
        }
    }

    private fun parseSizeCond(s: String): SizeCond? {
        when (s) {
            "empty", "0" -> return SizeCond.Empty
            "tiny" -> return SizeCond.Lt(10L * 1024)
            "large" -> return SizeCond.Between(16L * 1024 * 1024, 128L * 1024 * 1024)
            "huge" -> return SizeCond.Gt(128L * 1024 * 1024)
        }
        if (s.contains("..")) {
            val parts = s.split("..", limit = 2)
            val a = parseBytes(parts[0]) ?: return null
            val b = parseBytes(parts[1]) ?: return null
            return SizeCond.Between(minOf(a, b), maxOf(a, b))
        }
        return when {
            s.startsWith(">=") -> parseBytes(s.removePrefix(">="))?.let { SizeCond.Gt(it) }
            s.startsWith("<=") -> parseBytes(s.removePrefix("<="))?.let { SizeCond.Lt(it) }
            s.startsWith(">") -> parseBytes(s.removePrefix(">"))?.let { SizeCond.Gt(it) }
            s.startsWith("<") -> parseBytes(s.removePrefix("<"))?.let { SizeCond.Lt(it) }
            else -> parseBytes(s)?.let { SizeCond.Gt(it) }
        }
    }

    private fun parseBytes(raw: String): Long? {
        val s = raw.trim().lowercase()
        val (num, mult) = when {
            s.endsWith("gb") -> s.removeSuffix("gb") to (1024L * 1024 * 1024)
            s.endsWith("g") -> s.removeSuffix("g") to (1024L * 1024 * 1024)
            s.endsWith("mb") -> s.removeSuffix("mb") to (1024L * 1024)
            s.endsWith("m") -> s.removeSuffix("m") to (1024L * 1024)
            s.endsWith("kb") -> s.removeSuffix("kb") to 1024L
            s.endsWith("k") -> s.removeSuffix("k") to 1024L
            else -> s.removeSuffix("b") to 1L
        }
        val v = num.trim().toDoubleOrNull() ?: return null
        return (v * mult).toLong()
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
