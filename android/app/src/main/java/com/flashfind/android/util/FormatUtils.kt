package com.flashfind.android.util

import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

object FormatUtils {
    private val timeFmt = SimpleDateFormat("HH:mm", Locale.CHINA)
    private val dateFmt = SimpleDateFormat("MM-dd HH:mm", Locale.CHINA)
    private val fullDateFmt = SimpleDateFormat("yyyy-MM-dd HH:mm:ss", Locale.CHINA)

    fun formatSize(bytes: Long): String {
        if (bytes <= 0L) return "0 B"
        val kb = 1024.0
        val mb = kb * 1024.0
        val gb = mb * 1024.0
        return when {
            bytes >= gb -> String.format(Locale.US, "%.2f GB", bytes / gb)
            bytes >= mb -> String.format(Locale.US, "%.1f MB", bytes / mb)
            bytes >= kb -> String.format(Locale.US, "%.0f KB", bytes / kb)
            else -> "$bytes B"
        }
    }

    fun formatRelativeTime(modifiedMs: Long, nowMs: Long = System.currentTimeMillis()): String {
        if (modifiedMs <= 0L) return ""
        val diff = (nowMs - modifiedMs).coerceAtLeast(0L)
        return when {
            diff < 60_000L -> "刚刚"
            diff < 3_600_000L -> "${diff / 60_000L}分钟前"
            diff < 86_400_000L -> "今天 ${timeFmt.format(Date(modifiedMs))}"
            diff < 2 * 86_400_000L -> "昨天 ${timeFmt.format(Date(modifiedMs))}"
            else -> dateFmt.format(Date(modifiedMs))
        }
    }

    fun formatExactTime(modifiedMs: Long): String =
        if (modifiedMs <= 0L) "未知" else fullDateFmt.format(Date(modifiedMs))

    fun isTextPreviewable(ext: String): Boolean = ext in setOf(
        "txt", "md", "json", "xml", "csv", "log", "ini", "cfg", "conf",
        "yml", "yaml", "toml", "html", "htm", "css", "js", "ts", "kt",
        "java", "py", "rs", "c", "cpp", "h", "sh", "sql", "properties"
    )
}
