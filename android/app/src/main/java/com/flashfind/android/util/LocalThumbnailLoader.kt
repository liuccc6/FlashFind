package com.flashfind.android.util

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.ThumbnailUtils
import android.os.Build
import android.provider.MediaStore
import android.util.LruCache
import android.util.Size
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File

/**
 * 100% offline local thumbnail decoder with bounded LruCache (zero network libraries!).
 */
object LocalThumbnailLoader {
    private const val CACHE_KB = 12 * 1024 // Cap thumbnail memory at 12 MB
    private val cache = object : LruCache<String, Bitmap>(CACHE_KB) {
        override fun sizeOf(key: String, value: Bitmap): Int = value.byteCount / 1024
    }

    fun getCached(path: String): Bitmap? = cache.get(path)

    fun clear() = cache.evictAll()

    suspend fun loadThumbnail(path: String, isVideo: Boolean, targetPx: Int = 112): Bitmap? {
        cache.get(path)?.let { return it }
        return withContext(Dispatchers.IO) {
            val bmp = try {
                val file = File(path)
                if (!file.exists()) return@withContext null
                if (isVideo) {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        ThumbnailUtils.createVideoThumbnail(file, Size(targetPx, targetPx), null)
                    } else {
                        @Suppress("DEPRECATION")
                        ThumbnailUtils.createVideoThumbnail(path, MediaStore.Images.Thumbnails.MINI_KIND)
                    }
                } else {
                    decodeSampledBitmap(path, targetPx, targetPx)
                }
            } catch (_: Throwable) {
                null
            }
            if (bmp != null) {
                cache.put(path, bmp)
            }
            bmp
        }
    }

    suspend fun loadFullPreviewImage(path: String, maxPx: Int = 1440): Bitmap? =
        withContext(Dispatchers.IO) {
            try {
                decodeSampledBitmap(path, maxPx, maxPx)
            } catch (_: Throwable) {
                null
            }
        }

    private fun decodeSampledBitmap(path: String, reqW: Int, reqH: Int): Bitmap? {
        val opts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(path, opts)
        if (opts.outWidth <= 0 || opts.outHeight <= 0) return null

        var inSampleSize = 1
        val halfH = opts.outHeight / 2
        val halfW = opts.outWidth / 2
        while ((halfH / inSampleSize) >= reqH && (halfW / inSampleSize) >= reqW) {
            inSampleSize *= 2
        }

        val decodeOpts = BitmapFactory.Options().apply {
            this.inSampleSize = inSampleSize
            inPreferredConfig = Bitmap.Config.RGB_565
        }
        return BitmapFactory.decodeFile(path, decodeOpts)
    }
}
