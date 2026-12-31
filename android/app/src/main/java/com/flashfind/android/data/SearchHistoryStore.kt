package com.flashfind.android.data

import android.content.Context

/**
 * Pure-offline search history store with prefix & substring autocomplete suggestions.
 * Example: after searching `123456`, typing `123` immediately offers `123456` for 1-tap fill.
 */
class SearchHistoryStore(private val maxEntries: Int = 200) {

    data class Entry(val query: String, val count: Int, val lastUsedMs: Long)

    private val entries = ArrayList<Entry>()

    @Synchronized
    fun loadFromPrefs(context: Context) {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val raw = prefs.getString(KEY_HISTORY, "") ?: ""
        entries.clear()
        if (raw.isEmpty()) return
        for (line in raw.lineSequence()) {
            val parts = line.split('\t', limit = 3)
            if (parts.size == 3) {
                val count = parts[0].toIntOrNull() ?: 1
                val ts = parts[1].toLongOrNull() ?: 0L
                val q = parts[2].trim()
                if (q.isNotEmpty() && entries.size < maxEntries) {
                    entries.add(Entry(q, count, ts))
                }
            }
        }
    }

    @Synchronized
    fun saveToPrefs(context: Context) {
        val sb = StringBuilder()
        for (e in entries) {
            val clean = e.query.replace('\t', ' ').replace('\n', ' ').replace('\r', ' ')
            sb.append(e.count).append('\t').append(e.lastUsedMs).append('\t').append(clean).append('\n')
        }
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY_HISTORY, sb.toString())
            .apply()
    }

    @Synchronized
    fun record(rawQuery: String, nowMs: Long = System.currentTimeMillis()) {
        val q = rawQuery.trim()
        if (q.length < 2 || q.length > 120) return
        val existingIdx = entries.indexOfFirst { it.query.equals(q, ignoreCase = true) }
        if (existingIdx >= 0) {
            val prev = entries.removeAt(existingIdx)
            entries.add(0, Entry(q, prev.count + 1, nowMs))
        } else {
            entries.add(0, Entry(q, 1, nowMs))
            if (entries.size > maxEntries) {
                entries.subList(maxEntries, entries.size).clear()
            }
        }
    }

    @Synchronized
    fun suggest(input: String, limit: Int = 6): List<String> {
        val lower = input.trim().lowercase()
        if (lower.isEmpty()) {
            return entries.take(limit).map { it.query }
        }
        val scored = ArrayList<Triple<Int, Long, String>>()
        for (e in entries) {
            val el = e.query.lowercase()
            if (el == lower) continue
            val base = when {
                el.startsWith(lower) -> 1000
                el.contains(lower) -> 500
                else -> continue
            }
            scored.add(Triple(base + e.count.coerceAtMost(50) * 8, e.lastUsedMs, e.query))
        }
        scored.sortWith(compareByDescending<Triple<Int, Long, String>> { it.first }.thenByDescending { it.second })
        return scored.take(limit).map { it.third }
    }

    companion object {
        private const val PREFS_NAME = "flashfind_offline_history"
        private const val KEY_HISTORY = "queries_tsv"
    }
}
