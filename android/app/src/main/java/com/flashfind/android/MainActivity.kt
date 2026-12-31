package com.flashfind.android

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.database.ContentObserver
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.provider.Settings
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.core.content.ContextCompat
import androidx.lifecycle.lifecycleScope
import com.flashfind.android.data.FileCategory
import com.flashfind.android.data.FileItem
import com.flashfind.android.data.FileScanner
import com.flashfind.android.data.PinyinEngine
import com.flashfind.android.data.SearchEngine
import com.flashfind.android.data.SearchHistoryStore
import com.flashfind.android.data.SortOrder
import com.flashfind.android.ui.AppThemePref
import com.flashfind.android.ui.FlashFindTheme
import com.flashfind.android.ui.MainScreen
import com.flashfind.android.ui.MainUiState
import com.flashfind.android.ui.PermissionScreen
import com.flashfind.android.util.FileActions
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

class MainActivity : ComponentActivity() {

    private val hasPermission = MutableStateFlow(false)
    private val uiState = MutableStateFlow(MainUiState())

    @Volatile
    private var allFiles: List<FileItem> = emptyList()

    @Volatile
    private var pinyinEngine: PinyinEngine = PinyinEngine.empty()

    private val historyStore = SearchHistoryStore()
    private var scanJob: Job? = null
    private var filterJob: Job? = null
    private var historyRecordJob: Job? = null
    private var mediaObserver: ContentObserver? = null

    private val legacyPermLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) {
        checkPermissionAndScan(full = true)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()

        // Load compact 67 KB offline CJK Pinyin dictionary, local settings & search history
        val prefs = getSharedPreferences("flashfind_prefs", MODE_PRIVATE)
        val savedTheme = runCatching {
            AppThemePref.valueOf(prefs.getString("theme", AppThemePref.SYSTEM.name) ?: AppThemePref.SYSTEM.name)
        }.getOrDefault(AppThemePref.SYSTEM)
        val savedAdv = prefs.getBoolean("advanced_syntax", true)
        historyStore.loadFromPrefs(this)
        uiState.update {
            it.copy(
                themePref = savedTheme,
                enableAdvancedSyntax = savedAdv,
                historySuggestions = historyStore.suggest("", 6)
            )
        }
        lifecycleScope.launch(Dispatchers.IO) {
            try {
                assets.open("pinyin_table.bin").use { ins ->
                    pinyinEngine = PinyinEngine.load(ins)
                }
            } catch (_: Throwable) {
                pinyinEngine = PinyinEngine.empty()
            }
        }

        // Observe MediaStore changes so newly saved files bubble to top immediately
        val observer = object : ContentObserver(Handler(Looper.getMainLooper())) {
            override fun onChange(selfChange: Boolean) {
                if (hasPermission.value) refreshHotFolders()
            }
        }
        mediaObserver = observer
        try {
            contentResolver.registerContentObserver(
                MediaStore.Files.getContentUri("external"),
                true,
                observer
            )
        } catch (_: Throwable) {
            // Safe ignore on restricted ROMs
        }

        setContent {
            val granted by hasPermission.collectAsState()
            val state by uiState.collectAsState()
            val darkTheme = when (state.themePref) {
                AppThemePref.SYSTEM -> isSystemInDarkTheme()
                AppThemePref.DARK -> true
                AppThemePref.LIGHT -> false
            }

            FlashFindTheme(darkTheme = darkTheme) {
                if (!granted) {
                    PermissionScreen(onRequestPermission = { requestStoragePermission() })
                } else {
                    MainScreen(
                        state = state,
                        onQueryChange = { q ->
                            uiState.update {
                                it.copy(
                                    query = q,
                                    historySuggestions = historyStore.suggest(q, 6),
                                    sortOrder = if (q.isEmpty() && it.sortOrder == SortOrder.RELEVANCE) SortOrder.MODIFIED_DESC else it.sortOrder
                                )
                            }
                            runFilter()
                            scheduleHistoryRecord(q)
                        },
                        onSelectHistory = { histQuery ->
                            historyStore.record(histQuery)
                            historyStore.saveToPrefs(this)
                            uiState.update {
                                it.copy(
                                    query = histQuery,
                                    historySuggestions = historyStore.suggest(histQuery, 6)
                                )
                            }
                            runFilter()
                        },
                        onCategoryChange = { cat ->
                            uiState.update { it.copy(category = cat) }
                            runFilter()
                        },
                        onSortChange = { sort ->
                            uiState.update { it.copy(sortOrder = sort) }
                            runFilter()
                        },
                        onToggleHideNoise = { hide ->
                            uiState.update { it.copy(hideNoise = hide) }
                            runFilter()
                        },
                        onToggleAdvancedSyntax = { enabled ->
                            getSharedPreferences("flashfind_prefs", MODE_PRIVATE)
                                .edit().putBoolean("advanced_syntax", enabled).apply()
                            uiState.update { it.copy(enableAdvancedSyntax = enabled) }
                            runFilter()
                        },
                        onThemeChange = { pref ->
                            getSharedPreferences("flashfind_prefs", MODE_PRIVATE)
                                .edit().putString("theme", pref.name).apply()
                            uiState.update { it.copy(themePref = pref) }
                        },
                        onClearFolderScope = {
                            uiState.update { it.copy(folderScope = null) }
                            runFilter()
                        },
                        onRefresh = { startTwoStageScan() },
                        onOpenFile = { item ->
                            recordCurrentQueryNow()
                            FileActions.openFile(this, item.path)
                        },
                        onShareFile = { item ->
                            recordCurrentQueryNow()
                            FileActions.shareFile(this, item.path)
                        },
                        onViewFolder = { item ->
                            uiState.update {
                                it.copy(
                                    folderScope = item.parentPath,
                                    category = FileCategory.ALL,
                                    query = ""
                                )
                            }
                            runFilter()
                        },
                        onCopyPath = { item -> FileActions.copyToClipboard(this, "路径", item.path) },
                        onCopyName = { item -> FileActions.copyToClipboard(this, "文件名", item.name) },
                        onRenameFile = { item, newName ->
                            val res = FileActions.renameFile(this, item.path, newName)
                            res.onSuccess { newFile ->
                                val updated = FileScanner.buildFileItem(newFile)
                                allFiles = allFiles.map { if (it.path == item.path) updated else it }
                                    .sortedByDescending { it.modifiedMs }
                                Toast.makeText(this, "重命名成功", Toast.LENGTH_SHORT).show()
                                runFilter()
                            }.onFailure { err ->
                                Toast.makeText(this, err.message ?: "重命名失败", Toast.LENGTH_SHORT).show()
                            }
                        },
                        onDeleteFile = { item ->
                            if (FileActions.deleteFile(this, item.path)) {
                                allFiles = allFiles.filterNot { it.path == item.path }
                                uiState.update { it.copy(totalIndexedCount = allFiles.size) }
                                Toast.makeText(this, "已删除", Toast.LENGTH_SHORT).show()
                                runFilter()
                            } else {
                                Toast.makeText(this, "删除失败", Toast.LENGTH_SHORT).show()
                            }
                        }
                    )
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        val wasGranted = hasPermission.value
        checkPermissionAndScan(full = !wasGranted || allFiles.isEmpty())
        if (wasGranted && allFiles.isNotEmpty()) {
            // Instant hot-folder delta check so files just saved in WeChat/Browser jump to #1!
            refreshHotFolders()
        }
    }

    override fun onDestroy() {
        mediaObserver?.let {
            try {
                contentResolver.unregisterContentObserver(it)
            } catch (_: Throwable) {
            }
        }
        super.onDestroy()
    }

    private fun isStorageGranted(): Boolean {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            Environment.isExternalStorageManager()
        } else {
            ContextCompat.checkSelfPermission(
                this,
                Manifest.permission.READ_EXTERNAL_STORAGE
            ) == PackageManager.PERMISSION_GRANTED
        }
    }

    private fun requestStoragePermission() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            try {
                val intent = Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION).apply {
                    data = Uri.parse("package:$packageName")
                }
                startActivity(intent)
            } catch (_: Throwable) {
                startActivity(Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION))
            }
        } else {
            legacyPermLauncher.launch(
                arrayOf(
                    Manifest.permission.READ_EXTERNAL_STORAGE,
                    Manifest.permission.WRITE_EXTERNAL_STORAGE
                )
            )
        }
    }

    private fun checkPermissionAndScan(full: Boolean) {
        val granted = isStorageGranted()
        hasPermission.value = granted
        if (granted && full) {
            startTwoStageScan()
        }
    }

    private fun startTwoStageScan() {
        scanJob?.cancel()
        scanJob = lifecycleScope.launch {
            val t0 = System.currentTimeMillis()
            uiState.update { it.copy(isScanning = true) }

            // Stage 1: Instant newest-first MediaStore preview (<80ms)
            if (allFiles.isEmpty()) {
                val quick = withContext(Dispatchers.IO) {
                    FileScanner.quickScanMediaStore(contentResolver, limit = 500)
                }
                if (quick.isNotEmpty()) {
                    allFiles = quick
                    uiState.update { it.copy(totalIndexedCount = quick.size) }
                    runFilter()
                }
            }

            // Stage 2: Full external storage walk covering all docs/ZIP/APK/WeChat/QQ
            val fullList = withContext(Dispatchers.IO) {
                FileScanner.fullScanExternalStorage()
            }
            val elapsed = System.currentTimeMillis() - t0
            allFiles = fullList
            uiState.update {
                it.copy(
                    isScanning = false,
                    totalIndexedCount = fullList.size,
                    lastScanMs = elapsed
                )
            }
            runFilter()
        }
    }

    private fun refreshHotFolders() {
        lifecycleScope.launch(Dispatchers.IO) {
            val hot = FileScanner.scanHotFolders()
            if (hot.isEmpty()) return@launch
            val byPath = LinkedHashMap<String, FileItem>(allFiles.size + hot.size)
            for (h in hot) byPath[h.path] = h
            for (old in allFiles) {
                if (old.path !in byPath) byPath[old.path] = old
            }
            val merged = byPath.values.sortedByDescending { it.modifiedMs }
            allFiles = merged
            uiState.update { it.copy(totalIndexedCount = merged.size) }
            runFilter()
        }
    }

    private fun runFilter() {
        filterJob?.cancel()
        val snap = uiState.value
        val files = allFiles
        val py = pinyinEngine
        filterJob = lifecycleScope.launch(Dispatchers.Default) {
            val hits = SearchEngine.search(
                allFiles = files,
                query = snap.query,
                category = snap.category,
                sortOrder = snap.sortOrder,
                hideNoise = snap.hideNoise,
                folderScopePath = snap.folderScope,
                advancedSyntax = snap.enableAdvancedSyntax,
                pinyin = py
            )
            uiState.update { it.copy(hits = hits) }
        }
    }

    private fun scheduleHistoryRecord(query: String) {
        historyRecordJob?.cancel()
        val trimmed = query.trim()
        if (trimmed.length < 2) return
        historyRecordJob = lifecycleScope.launch {
            delay(1200)
            if (uiState.value.query.trim() == trimmed && uiState.value.hits.isNotEmpty()) {
                historyStore.record(trimmed)
                historyStore.saveToPrefs(this@MainActivity)
                uiState.update { it.copy(historySuggestions = historyStore.suggest(it.query, 6)) }
            }
        }
    }

    private fun recordCurrentQueryNow() {
        val q = uiState.value.query.trim()
        if (q.length >= 2) {
            historyStore.record(q)
            historyStore.saveToPrefs(this)
            uiState.update { it.copy(historySuggestions = historyStore.suggest(it.query, 6)) }
        }
    }
}
