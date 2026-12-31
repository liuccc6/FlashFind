package com.flashfind.android.util

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.media.MediaScannerConnection
import android.webkit.MimeTypeMap
import android.widget.Toast
import androidx.core.content.FileProvider
import java.io.File

object FileActions {

    fun mimeTypeFor(file: File): String {
        val ext = file.extension.lowercase()
        if (ext == "apk") return "application/vnd.android.package-archive"
        if (ext == "md") return "text/plain"
        return MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "*/*"
    }

    fun openFile(context: Context, path: String) {
        val file = File(path)
        if (!file.exists()) {
            Toast.makeText(context, "文件不存在或已被移动", Toast.LENGTH_SHORT).show()
            return
        }
        try {
            val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)
            val intent = Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(uri, mimeTypeFor(file))
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            context.startActivity(Intent.createChooser(intent, "选择应用打开"))
        } catch (_: Throwable) {
            Toast.makeText(context, "未找到可打开此类型文件的应用", Toast.LENGTH_SHORT).show()
        }
    }

    fun shareFile(context: Context, path: String) {
        val file = File(path)
        if (!file.exists()) {
            Toast.makeText(context, "文件不存在", Toast.LENGTH_SHORT).show()
            return
        }
        try {
            val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)
            val intent = Intent(Intent.ACTION_SEND).apply {
                type = mimeTypeFor(file)
                putExtra(Intent.EXTRA_STREAM, uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            context.startActivity(Intent.createChooser(intent, "分享文件"))
        } catch (_: Throwable) {
            Toast.makeText(context, "无法调用系统分享", Toast.LENGTH_SHORT).show()
        }
    }

    fun copyToClipboard(context: Context, label: String, text: String) {
        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
        cm.setPrimaryClip(ClipData.newPlainText(label, text))
        Toast.makeText(context, "已复制: $label", Toast.LENGTH_SHORT).show()
    }

    fun renameFile(context: Context, oldPath: String, newName: String): Result<File> {
        val clean = newName.trim()
        if (clean.isEmpty() || clean.contains('/') || clean.contains('\\') || clean == "." || clean == "..") {
            return Result.failure(IllegalArgumentException("文件名包含非法字符"))
        }
        val oldFile = File(oldPath)
        if (!oldFile.exists()) return Result.failure(IllegalStateException("原文件不存在"))
        val target = File(oldFile.parentFile, clean)
        if (target.exists()) return Result.failure(IllegalStateException("目标文件名已存在"))
        val ok = oldFile.renameTo(target)
        return if (ok) {
            MediaScannerConnection.scanFile(context, arrayOf(oldPath, target.absolutePath), null, null)
            Result.success(target)
        } else {
            Result.failure(IllegalStateException("重命名失败（请检查存储权限）"))
        }
    }

    fun deleteFile(context: Context, path: String): Boolean {
        val file = File(path)
        if (!file.exists()) return false
        val ok = file.delete()
        if (ok) {
            MediaScannerConnection.scanFile(context, arrayOf(path), null, null)
        }
        return ok
    }
}
