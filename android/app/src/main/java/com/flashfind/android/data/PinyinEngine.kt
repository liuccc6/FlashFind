package com.flashfind.android.data

import java.io.BufferedInputStream
import java.io.DataInputStream
import java.io.InputStream

/**
 * Pure-offline Chinese Pinyin (full pinyin, initials, heteronyms) & fuzzy matcher.
 * Loads the ~50 KB `assets/pinyin_table.bin` in ~1 ms with <150 KB RAM footprint.
 */
class PinyinEngine private constructor(
    private val syllables: Array<String>,
    private val primary: ShortArray,
    private val heteronyms: Map<Int, IntArray>
) {
    companion object {
        private const val CJK_START = 0x4E00
        private const val CJK_END = 0x9FFF
        private const val NONE_ID = -1

        fun load(stream: InputStream): PinyinEngine {
            DataInputStream(BufferedInputStream(stream, 16 * 1024)).use { dis ->
                val magic = ByteArray(4)
                dis.readFully(magic)
                require(magic[0] == 'F'.code.toByte() && magic[1] == 'F'.code.toByte()
                    && magic[2] == 'P'.code.toByte() && magic[3] == 'Y'.code.toByte()) {
                    "Invalid pinyin_table.bin magic"
                }
                val sylCount = dis.readUnsignedShort()
                val primaryCount = dis.readUnsignedShort()
                val heteroCount = dis.readInt()

                val syllables = Array(sylCount) {
                    val len = dis.readUnsignedByte()
                    val buf = ByteArray(len)
                    dis.readFully(buf)
                    String(buf, Charsets.US_ASCII)
                }

                val primary = ShortArray(primaryCount) { dis.readShort() }

                val heteroMap = HashMap<Int, MutableList<Int>>(heteroCount / 2 + 16)
                repeat(heteroCount) {
                    val off = dis.readUnsignedShort()
                    val altId = dis.readUnsignedShort()
                    heteroMap.getOrPut(off) { ArrayList(2) }.add(altId)
                }
                val compactHetero = heteroMap.mapValues { it.value.toIntArray() }
                return PinyinEngine(syllables, primary, compactHetero)
            }
        }

        /** Lightweight fallback table for unit tests without assets if needed. */
        fun empty(): PinyinEngine = PinyinEngine(emptyArray(), ShortArray(0), emptyMap())

        fun isCjk(ch: Char): Boolean {
            val c = ch.code
            return c in CJK_START..CJK_END
        }

        fun containsCjk(s: String): Boolean {
            for (i in s.indices) {
                if (isCjk(s[i])) return true
            }
            return false
        }
    }

    data class MatchResult(val score: Int, val indices: IntArray)

    fun readingsFor(ch: Char): List<String> {
        val code = ch.code
        if (code < CJK_START || code > CJK_END) return emptyList()
        val idx = code - CJK_START
        if (idx >= primary.size) return emptyList()
        val id = primary[idx].toInt() and 0xFFFF
        if (id == 0xFFFF || id >= syllables.size) return emptyList()

        val alts = heteronyms[idx]
        if (alts == null) return listOf(syllables[id])
        val list = ArrayList<String>(1 + alts.size)
        list.add(syllables[id])
        for (a in alts) {
            if (a in syllables.indices) list.add(syllables[a])
        }
        return list
    }

    fun match(name: String, tokenLower: String, hasCjk: Boolean): MatchResult? {
        if (tokenLower.isEmpty()) return MatchResult(0, IntArray(0))

        // 1. Direct case-insensitive substring match (handles Chinese & English exact/prefix/contains)
        val lowerName = name.lowercase()
        val directPos = lowerName.indexOf(tokenLower)
        if (directPos >= 0) {
            var score = 500
            if (directPos == 0) {
                score += 180
                if (tokenLower.length == lowerName.length) score += 220
                else if (lowerName.getOrNull(tokenLower.length) == '.') score += 170
            } else if (isWordSep(name[directPos - 1])) {
                score += 80
            }
            score -= (name.length - tokenLower.length).coerceAtMost(50)
            val indices = IntArray(tokenLower.length) { directPos + it }
            return MatchResult(score, indices)
        }

        // 2. Chinese Pinyin (full pinyin / initials / heteronym / mixed ASCII+Pinyin)
        if (hasCjk && primary.isNotEmpty() && isAllAscii(tokenLower)) {
            val pyHit = matchPinyin(name, tokenLower)
            if (pyHit != null) return pyHit
        }

        // 3. Fuzzy CamelCase / word-boundary subsequence
        return matchFuzzySubsequence(name, tokenLower)
    }

    private fun matchPinyin(name: String, tokenLower: String): MatchResult? {
        if (tokenLower.length > 48) return null
        val n = name.length
        val readings = Array<List<String>>(n) { i ->
            val ch = name[i]
            if (isCjk(ch)) readingsFor(ch) else emptyList()
        }
        val asciiLower = CharArray(n) { name[it].lowercaseChar() }

        var bestScore = Int.MIN_VALUE
        var bestIndices: IntArray? = null
        val scratch = IntArray(tokenLower.length.coerceAtLeast(n))

        for (start in 0 until n) {
            if (!startsWithChar(readings[start], asciiLower[start], tokenLower[0])) continue
            val outLen = IntArray(1)
            val score = matchFrom(readings, asciiLower, start, tokenLower, 0, scratch, 0, outLen, true)
            if (score != Int.MIN_VALUE) {
                var total = score
                if (start == 0) total += 110
                total -= (n - outLen[0]).coerceAtLeast(0).coerceAtMost(45)
                if (total > bestScore) {
                    bestScore = total
                    bestIndices = scratch.copyOf(outLen[0])
                }
            }
        }
        return bestIndices?.let { MatchResult(bestScore, it) }
    }

    private fun startsWithChar(pyList: List<String>, ascii: Char, target: Char): Boolean {
        if (pyList.isEmpty()) return ascii == target
        for (p in pyList) {
            if (p.isNotEmpty() && p[0] == target) return true
        }
        return false
    }

    private fun matchFrom(
        readings: Array<List<String>>,
        ascii: CharArray,
        ci: Int,
        token: String,
        ti: Int,
        scratch: IntArray,
        depth: Int,
        outLen: IntArray,
        contiguous: Boolean
    ): Int {
        if (ti >= token.length) {
            outLen[0] = depth
            return if (contiguous) 460 else 370
        }
        if (ci >= readings.size) return Int.MIN_VALUE

        val pyList = readings[ci]
        if (pyList.isNotEmpty()) {
            val remLen = token.length - ti
            for (py in pyList) {
                if (py.isEmpty() || py[0] != token[ti]) continue
                if (remLen >= py.length && token.regionMatches(ti, py, 0, py.length)) {
                    scratch[depth] = ci
                    val sub = matchFrom(readings, ascii, ci + 1, token, ti + py.length, scratch, depth + 1, outLen, contiguous)
                    if (sub != Int.MIN_VALUE) return sub + 35
                } else if (remLen < py.length && py.regionMatches(0, token, ti, remLen)) {
                    scratch[depth] = ci
                    outLen[0] = depth + 1
                    return if (contiguous) 470 else 385
                }
                if (py.length > 1) {
                    scratch[depth] = ci
                    val sub = matchFrom(readings, ascii, ci + 1, token, ti + 1, scratch, depth + 1, outLen, contiguous)
                    if (sub != Int.MIN_VALUE) return sub + 20
                }
            }
        } else if (ascii[ci] == token[ti]) {
            scratch[depth] = ci
            val sub = matchFrom(readings, ascii, ci + 1, token, ti + 1, scratch, depth + 1, outLen, contiguous)
            if (sub != Int.MIN_VALUE) return sub + 25
        }

        if (ti > 0 && ci + 1 < readings.size) {
            val limit = (ci + 7).coerceAtMost(readings.size)
            for (nextCi in (ci + 1) until limit) {
                if (startsWithChar(readings[nextCi], ascii[nextCi], token[ti])) {
                    val sub = matchFrom(readings, ascii, nextCi, token, ti, scratch, depth, outLen, false)
                    if (sub != Int.MIN_VALUE) return sub - (nextCi - ci) * 6
                }
            }
        }
        return Int.MIN_VALUE
    }

    private fun matchFuzzySubsequence(name: String, tokenLower: String): MatchResult? {
        if (tokenLower.length < 2 || tokenLower.length > name.length) return null
        val boundaryIdx = IntArray(tokenLower.length)
        var ti = 0
        for (i in name.indices) {
            val c = name[i]
            val isBoundary = i == 0 || isWordSep(name[i - 1]) || (c.isUpperCase() && name[i - 1].isLowerCase())
            if (isBoundary && c.lowercaseChar() == tokenLower[ti]) {
                boundaryIdx[ti++] = i
                if (ti == tokenLower.length) {
                    return MatchResult(390 + tokenLower.length * 20, boundaryIdx)
                }
            }
        }
        return null
    }

    private fun isAllAscii(s: String): Boolean {
        for (i in s.indices) if (s[i].code > 127) return false
        return true
    }

    private fun isWordSep(c: Char): Boolean =
        c.isWhitespace() || c == '_' || c == '-' || c == '.' || c == '/' || c == '(' || c == '[' || c == '（' || c == '【'
}
