package com.flashfind.android.data

enum class FileCategory(val label: String) {
    ALL("全部"),
    TODAY("今天"),
    DOCUMENT("文档"),
    IMAGE("图片"),
    VIDEO("视频"),
    AUDIO("音频"),
    ARCHIVE("压缩包"),
    APK("APK"),
    DOWNLOAD("下载");

    companion object {
        fun classify(extensionLower: String, relativePathLower: String): FileCategory {
            return when (extensionLower) {
                "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx",
                "txt", "md", "rtf", "csv", "wps", "et", "dps", "epub", "odt" -> DOCUMENT
                "jpg", "jpeg", "png", "webp", "gif", "bmp", "heic", "heif", "avif", "svg", "ico" -> IMAGE
                "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "3gp", "m4v", "ts" -> VIDEO
                "mp3", "flac", "wav", "aac", "ogg", "m4a", "amr", "opus", "wma" -> AUDIO
                "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "iso" -> ARCHIVE
                "apk", "apks", "xapk" -> APK
                else -> if (relativePathLower.startsWith("download/") || relativePathLower.contains("/download/")) {
                    DOWNLOAD
                } else {
                    ALL
                }
            }
        }
    }
}

enum class SortOrder(val label: String) {
    MODIFIED_DESC("最新优先"),
    RELEVANCE("相关性"),
    SIZE_DESC("文件大小"),
    NAME_ASC("按名称")
}

enum class TimeBucket(val title: String) {
    TODAY("今天 · 刚保存"),
    YESTERDAY("昨天"),
    THIS_WEEK("近 7 天"),
    EARLIER("更早")
}

data class FileItem(
    val path: String,
    val name: String,
    val parentPath: String,
    val relativePath: String,
    val extension: String,
    val sizeBytes: Long,
    val modifiedMs: Long,
    val category: FileCategory,
    val sourceBadge: String?,
    val isDownloadDir: Boolean,
    val isNoise: Boolean,
    val hasCjk: Boolean
)

data class SearchHit(
    val item: FileItem,
    val score: Int,
    val matchIndices: IntArray
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is SearchHit) return false
        return item == other.item && score == other.score && matchIndices.contentEquals(other.matchIndices)
    }

    override fun hashCode(): Int {
        var r = item.hashCode()
        r = 31 * r + score
        r = 31 * r + matchIndices.contentHashCode()
        return r
    }
}
