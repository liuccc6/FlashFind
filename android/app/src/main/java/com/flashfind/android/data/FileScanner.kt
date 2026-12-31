package com.flashfind.android.data

import android.content.ContentResolver
import android.os.Environment
import android.provider.MediaStore
import java.io.File

/**
 * Pure-offline, two-stage Android storage scanner:
 * Stage 1 (<80 ms): Queries MediaStore.Files ordered by DATE_MODIFIED DESC for instant first paint.
 * Stage 2 (Background): Walks /storage/emulated/0 thoroughly to include ALL non-media files
 * (PDF, Office, ZIP, APK, WeChat/QQ downloads, custom folders) with smart noise filtering and
 * human-friendly Chinese source badges (`微信`, `QQ`, `下载`, `截图`, `相机`, `文档`).
 */
object FileScanner {

    private val externalRoot: File
        get() = Environment.getExternalStorageDirectory()

    private val externalRootPath: String
        get() = externalRoot.absolutePath.trimEnd('/')

    private val noisyDirNames = setOf(
        ".thumbnails", ".trash", ".trashbin", ".cache", ".nomedia",
        "cache", "cache2", "code_cache", "gpucache", "shadercache",
        "lost+found", ".git", "node_modules", "obb", "temp", "tmp",
        ".estrongs", ".backups", "thumbnails", "thumb"
    )

    private val noisyExtensions = setOf(
        "tmp", "temp", "bak", "nomedia", "exo", "crdownload",
        "part", "lock", "journal", "wal", "shm", "log"
    )

    /** Stage 1: Fast initial batch sorted newest-first from MediaStore (<80ms). */
    fun quickScanMediaStore(resolver: ContentResolver, limit: Int = 500): List<FileItem> {
        val result = ArrayList<FileItem>(limit)
        val rootPath = externalRootPath
        val uri = MediaStore.Files.getContentUri("external")
        val projection = arrayOf(
            MediaStore.Files.FileColumns.DATA,
            MediaStore.Files.FileColumns.SIZE,
            MediaStore.Files.FileColumns.DATE_MODIFIED
        )
        val sortOrder = "${MediaStore.Files.FileColumns.DATE_MODIFIED} DESC"
        try {
            resolver.query(uri, projection, null, null, sortOrder)?.use { cursor ->
                val dataCol = cursor.getColumnIndex(MediaStore.Files.FileColumns.DATA)
                val sizeCol = cursor.getColumnIndex(MediaStore.Files.FileColumns.SIZE)
                val modCol = cursor.getColumnIndex(MediaStore.Files.FileColumns.DATE_MODIFIED)
                if (dataCol < 0) return emptyList()

                while (cursor.moveToNext() && result.size < limit) {
                    val path = cursor.getString(dataCol) ?: continue
                    val f = File(path)
                    if (!f.exists() || f.isDirectory) continue
                    val size = if (sizeCol >= 0) cursor.getLong(sizeCol) else f.length()
                    val modSec = if (modCol >= 0) cursor.getLong(modCol) else (f.lastModified() / 1000L)
                    val modMs = if (modSec > 0) modSec * 1000L else f.lastModified()
                    result.add(buildFileItem(f, rootPath, size, modMs))
                }
            }
        } catch (_: Throwable) {
            // Fall back cleanly to direct filesystem scan
        }
        result.sortByDescending { it.modifiedMs }
        return result
    }

    /** Stage 2: Complete external storage scan sorted strictly by modifiedMs DESC. */
    fun fullScanExternalStorage(isCancelled: () -> Boolean = { false }): List<FileItem> {
        val root = externalRoot
        if (!root.exists() || !root.canRead()) return emptyList()
        val rootPath = externalRootPath
        val items = ArrayList<FileItem>(4096)
        val stack = ArrayDeque<Pair<File, Boolean>>() // (dir, inheritedNoise)
        stack.addLast(root to false)

        while (stack.isNotEmpty() && !isCancelled()) {
            val (dir, parentNoise) = stack.removeLast()
            val children = dir.listFiles() ?: continue
            for (child in children) {
                if (isCancelled()) break
                val name = child.name
                if (child.isDirectory) {
                    val relLower = relativePathOf(child.absolutePath, rootPath).lowercase()
                    // Skip restricted/huge internal app caches to stay fast & clean
                    if (relLower == "android/obb" || relLower.startsWith("android/data/") && relLower.contains("/cache")) {
                        continue
                    }
                    val dirNoise = parentNoise || isNoisyDirectory(name, relLower)
                    // Don't recurse deeply into hidden system caches unless top-level Android/data
                    if (relLower == "android/data") continue
                    stack.addLast(child to dirNoise)
                } else {
                    val item = buildFileItem(
                        file = child,
                        rootPath = rootPath,
                        sizeBytes = child.length(),
                        modifiedMs = child.lastModified(),
                        inheritedNoise = parentNoise
                    )
                    items.add(item)
                }
            }
        }

        items.sortByDescending { it.modifiedMs }
        return items
    }

    /** Ultra-fast incremental refresh of hot user directories on ON_RESUME (WeChat/QQ/Download/DCIM/Documents). */
    fun scanHotFolders(): List<FileItem> {
        val root = externalRoot
        if (!root.exists()) return emptyList()
        val rootPath = externalRootPath
        val hotRelDirs = listOf(
            "Download",
            "Download/WeiXin",
            "Download/QQ",
            "DCIM/Camera",
            "DCIM/Screenshots",
            "Pictures/Screenshots",
            "Pictures/WeiXin",
            "Pictures",
            "Documents",
            "Movies",
            "Tencent/QQfile_recv",
            "Tencent/MicroMsg/Download"
        )
        val out = ArrayList<FileItem>(256)
        val seen = HashSet<String>(256)

        for (rel in hotRelDirs) {
            val dir = File(root, rel)
            if (!dir.exists() || !dir.isDirectory) continue
            val files = dir.listFiles() ?: continue
            for (f in files) {
                if (f.isFile && seen.add(f.absolutePath)) {
                    out.add(buildFileItem(f, rootPath, f.length(), f.lastModified()))
                }
            }
        }
        out.sortByDescending { it.modifiedMs }
        return out
    }

    fun buildFileItem(
        file: File,
        rootPath: String = externalRootPath,
        sizeBytes: Long = file.length(),
        modifiedMs: Long = file.lastModified(),
        inheritedNoise: Boolean = false
    ): FileItem {
        val path = file.absolutePath
        val name = file.name
        val parentPath = file.parent ?: rootPath
        val rel = relativePathOf(path, rootPath)
        val relLower = rel.lowercase()
        val ext = name.substringAfterLast('.', "").lowercase().let { if (it == name.lowercase()) "" else it }
        val category = FileCategory.classify(ext, relLower)
        val isDownload = relLower.startsWith("download/") || relLower.contains("/download/")
            || relLower.contains("weixin") || relLower.contains("qqfile_recv")
        val noise = inheritedNoise || isNoisyFile(name, ext, relLower, sizeBytes)
        val badge = detectSourceBadge(relLower)

        return FileItem(
            path = path,
            name = name,
            parentPath = parentPath,
            relativePath = rel,
            extension = ext,
            sizeBytes = sizeBytes,
            modifiedMs = modifiedMs,
            category = category,
            sourceBadge = badge,
            isDownloadDir = isDownload,
            isNoise = noise,
            hasCjk = PinyinEngine.containsCjk(name)
        )
    }

    fun relativePathOf(absPath: String, rootPath: String): String {
        return if (absPath.startsWith(rootPath)) {
            absPath.substring(rootPath.length).trimStart('/')
        } else {
            absPath
        }
    }

    fun isNoisyDirectory(dirName: String, relLower: String): Boolean {
        val lower = dirName.lowercase()
        if (lower.startsWith(".")) return true
        if (lower in noisyDirNames) return true
        if (relLower.startsWith("android/")) return true
        return false
    }

    fun isNoisyFile(name: String, extLower: String, relLower: String, sizeBytes: Long): Boolean {
        if (name.startsWith(".") || name.startsWith("~$")) return true
        if (extLower in noisyExtensions) return true
        if (relLower.contains("/.thumbnails/") || relLower.contains("/.trash/") || relLower.contains("/cache/")) {
            return true
        }
        if (sizeBytes == 0L && (extLower.isEmpty() || extLower == "nomedia")) return true
        return false
    }

    fun detectSourceBadge(relLower: String): String? {
        return when {
            relLower.contains("weixin") || relLower.contains("micromsg") || relLower.contains("wechat") -> "微信"
            relLower.contains("qqfile_recv") || relLower.contains("tencent/qq") || relLower.startsWith("download/qq/") -> "QQ"
            relLower.contains("screenshot") || relLower.contains("截屏") -> "截图"
            relLower.startsWith("dcim/camera/") -> "相机"
            relLower.startsWith("download/") -> "下载"
            relLower.startsWith("documents/") -> "文档"
            relLower.startsWith("recordings/") || relLower.contains("soundrecorder") -> "录音"
            relLower.startsWith("pictures/") -> "相册"
            relLower.startsWith("movies/") -> "视频"
            relLower.startsWith("music/") -> "音乐"
            else -> null
        }
    }
}
