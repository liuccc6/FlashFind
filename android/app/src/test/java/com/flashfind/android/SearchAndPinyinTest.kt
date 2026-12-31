package com.flashfind.android

import com.flashfind.android.data.FileCategory
import com.flashfind.android.data.FileItem
import com.flashfind.android.data.FileScanner
import com.flashfind.android.data.PinyinEngine
import com.flashfind.android.data.SearchEngine
import com.flashfind.android.data.SortOrder
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class SearchAndPinyinTest {

    private fun loadRealPinyinEngine(): PinyinEngine {
        val asset = File("src/main/assets/pinyin_table.bin")
        assertTrue("pinyin_table.bin must exist at ${asset.absolutePath}", asset.exists())
        return asset.inputStream().use { PinyinEngine.load(it) }
    }

    private fun sampleItem(
        name: String,
        relDir: String,
        ext: String,
        modifiedMs: Long,
        size: Long = 1024,
        isNoise: Boolean = false
    ): FileItem {
        val rel = "$relDir/$name"
        val relLower = rel.lowercase()
        return FileItem(
            path = "/storage/emulated/0/$rel",
            name = name,
            parentPath = "/storage/emulated/0/$relDir",
            relativePath = rel,
            extension = ext,
            sizeBytes = size,
            modifiedMs = modifiedMs,
            category = FileCategory.classify(ext, relLower),
            sourceBadge = FileScanner.detectSourceBadge(relLower),
            isDownloadDir = relLower.startsWith("download/") || relLower.contains("weixin"),
            isNoise = isNoise,
            hasCjk = PinyinEngine.containsCjk(name)
        )
    }

    @Test
    fun offlinePinyinMatchesFullInitialsAndHeteronyms() {
        val py = loadRealPinyinEngine()

        val m1 = py.match("2026电子发票报销单.pdf", "dzfp", true)
        assertNotNull(m1)
        assertTrue(m1!!.indices.contentEquals(intArrayOf(4, 5, 6, 7)))

        val m2 = py.match("2026电子发票报销单.pdf", "fapiao", true)
        assertNotNull(m2)
        assertTrue(m2!!.indices.contentEquals(intArrayOf(6, 7)))

        val m3 = py.match("中国银行账单.xlsx", "zgyh", true)
        assertNotNull(m3)
        assertTrue(m3!!.indices.contentEquals(intArrayOf(0, 1, 2, 3)))
    }

    @Test
    fun defaultViewShowsNewestSavedFilesFirstAndHidesNoise() {
        val py = loadRealPinyinEngine()
        val now = 1_767_160_000_000L
        val items = listOf(
            sampleItem("旧文档.pdf", "Documents", "pdf", now - 86_400_000L * 5),
            sampleItem("刚收到的合同.docx", "Download/WeiXin", "docx", now - 30_000L),
            sampleItem("刚刚截屏.png", "DCIM/Screenshots", "png", now - 5_000L),
            sampleItem(".thumb_12345.tmp", "DCIM/.thumbnails", "tmp", now - 1_000L, isNoise = true)
        )

        val defaultHits = SearchEngine.search(
            allFiles = items,
            query = "",
            category = FileCategory.ALL,
            sortOrder = SortOrder.MODIFIED_DESC,
            hideNoise = true,
            nowMs = now,
            pinyin = py
        )

        assertEquals(3, defaultHits.size)
        assertEquals("刚刚截屏.png", defaultHits[0].item.name)
        assertEquals("截图", defaultHits[0].item.sourceBadge)
        assertEquals("刚收到的合同.docx", defaultHits[1].item.name)
        assertEquals("微信", defaultHits[1].item.sourceBadge)
        assertEquals("旧文档.pdf", defaultHits[2].item.name)

        // Pinyin search finds WeChat contract immediately
        val pyHits = SearchEngine.search(
            allFiles = items,
            query = "ht",
            category = FileCategory.DOCUMENT,
            sortOrder = SortOrder.MODIFIED_DESC,
            hideNoise = true,
            nowMs = now,
            pinyin = py
        )
        assertEquals(1, pyHits.size)
        assertEquals("刚收到的合同.docx", pyHits[0].item.name)
    }

    @Test
    fun noiseFilterDetectsJunkCorrectly() {
        assertTrue(FileScanner.isNoisyFile(".nomedia", "nomedia", "dcim/.nomedia", 0))
        assertTrue(FileScanner.isNoisyFile("temp.tmp", "tmp", "download/temp.tmp", 128))
        assertFalse(FileScanner.isNoisyFile("简历2026.pdf", "pdf", "download/weixin/简历2026.pdf", 88000))
    }

    @Test
    fun searchHistoryPrefixSuggestionsWorkOffline() {
        val store = com.flashfind.android.data.SearchHistoryStore()
        store.record("123456", 1000L)
        store.record("电子发票", 2000L)
        store.record("abc123", 3000L)

        val hits = store.suggest("123", 5)
        assertEquals(listOf("123456", "abc123"), hits)
        assertTrue(store.suggest("123456", 5).isEmpty())
    }

    @Test
    fun advancedSyntaxSupportsOrWildcardRegexSizeAndToggle() {
        val py = loadRealPinyinEngine()
        val now = 1_767_160_000_000L
        val items = listOf(
            sampleItem("2026电子发票.pdf", "Download/WeiXin", "pdf", now - 60_000L, size = 2 * 1024 * 1024),
            sampleItem("季度合同.docx", "Documents", "docx", now - 120_000L, size = 500 * 1024),
            sampleItem("大视频.mp4", "Movies", "mp4", now - 180_000L, size = 200L * 1024 * 1024)
        )

        // OR operator
        val orHits = SearchEngine.search(items, "ext:pdf | ext:docx", FileCategory.ALL, SortOrder.MODIFIED_DESC, true, advancedSyntax = true, nowMs = now, pinyin = py)
        assertEquals(2, orHits.size)

        // Wildcard + size range
        val wildHits = SearchEngine.search(items, "2026*.pdf size:1mb..10mb", FileCategory.ALL, SortOrder.MODIFIED_DESC, true, advancedSyntax = true, nowMs = now, pinyin = py)
        assertEquals(1, wildHits.size)
        assertEquals("2026电子发票.pdf", wildHits[0].item.name)

        // Regex
        val rxHits = SearchEngine.search(items, "regex:^季度.*\\.docx$", FileCategory.ALL, SortOrder.MODIFIED_DESC, true, advancedSyntax = true, nowMs = now, pinyin = py)
        assertEquals(1, rxHits.size)
        assertEquals("季度合同.docx", rxHits[0].item.name)

        // Disabled mode treats `ext:pdf` literally -> 0 hits
        val offHits = SearchEngine.search(items, "ext:pdf", FileCategory.ALL, SortOrder.MODIFIED_DESC, true, advancedSyntax = false, nowMs = now, pinyin = py)
        assertEquals(0, offHits.size)
    }
}
