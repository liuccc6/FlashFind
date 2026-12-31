package com.flashfind.android.ui

import android.graphics.Bitmap
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Clear
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.res.painterResource
import com.flashfind.android.R
import com.flashfind.android.data.FileCategory
import com.flashfind.android.data.FileItem
import com.flashfind.android.data.SearchEngine
import com.flashfind.android.data.SearchHit
import com.flashfind.android.data.SortOrder
import com.flashfind.android.data.TimeBucket
import com.flashfind.android.util.FormatUtils
import com.flashfind.android.util.LocalThumbnailLoader

enum class AppThemePref(val label: String) {
    SYSTEM("跟随系统"),
    LIGHT("亮色"),
    DARK("暗色")
}

data class MainUiState(
    val query: String = "",
    val category: FileCategory = FileCategory.ALL,
    val sortOrder: SortOrder = SortOrder.MODIFIED_DESC,
    val hideNoise: Boolean = true,
    val enableAdvancedSyntax: Boolean = true,
    val themePref: AppThemePref = AppThemePref.SYSTEM,
    val folderScope: String? = null,
    val isScanning: Boolean = true,
    val totalIndexedCount: Int = 0,
    val lastScanMs: Long = 0,
    val historySuggestions: List<String> = emptyList(),
    val hits: List<SearchHit> = emptyList()
)

private sealed interface ListRow {
    data class SectionHeader(val title: String, val count: Int) : ListRow
    data class Entry(val hit: SearchHit) : ListRow
}

@Composable
fun MainScreen(
    state: MainUiState,
    onQueryChange: (String) -> Unit,
    onSelectHistory: (String) -> Unit,
    onCategoryChange: (FileCategory) -> Unit,
    onSortChange: (SortOrder) -> Unit,
    onToggleHideNoise: (Boolean) -> Unit,
    onToggleAdvancedSyntax: (Boolean) -> Unit,
    onThemeChange: (AppThemePref) -> Unit,
    onClearFolderScope: () -> Unit,
    onRefresh: () -> Unit,
    onOpenFile: (FileItem) -> Unit,
    onShareFile: (FileItem) -> Unit,
    onViewFolder: (FileItem) -> Unit,
    onCopyPath: (FileItem) -> Unit,
    onCopyName: (FileItem) -> Unit,
    onRenameFile: (FileItem, String) -> Unit,
    onDeleteFile: (FileItem) -> Unit
) {
    var selectedForMenu by remember { mutableStateOf<FileItem?>(null) }
    var previewItem by remember { mutableStateOf<FileItem?>(null) }
    var showSortMenu by remember { mutableStateOf(false) }
    var showSettings by remember { mutableStateOf(false) }

    val rows = remember(state.hits, state.sortOrder) {
        if (state.sortOrder == SortOrder.MODIFIED_DESC) {
            buildGroupedRows(state.hits)
        } else {
            state.hits.map { ListRow.Entry(it) }
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background)
            .statusBarsPadding()
    ) {
        // 1. Sleek Top Search Bar
        Surface(
            color = MaterialTheme.colorScheme.surface,
            tonalElevation = 1.dp,
            modifier = Modifier.fillMaxWidth()
        ) {
            Column(modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(48.dp)
                        .clip(RoundedCornerShape(14.dp))
                        .background(MaterialTheme.colorScheme.surfaceVariant)
                        .padding(horizontal = 12.dp)
                ) {
                    Icon(
                        imageVector = Icons.Default.Search,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.size(20.dp)
                    )
                    Spacer(Modifier.width(8.dp))
                    Box(modifier = Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                        if (state.query.isEmpty()) {
                            Text(
                                text = "搜文件名、拼音首字母、微信/下载…",
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                style = MaterialTheme.typography.bodyMedium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                            )
                        }
                        BasicTextField(
                            value = state.query,
                            onValueChange = onQueryChange,
                            singleLine = true,
                            textStyle = MaterialTheme.typography.bodyLarge.copy(
                                color = MaterialTheme.colorScheme.onSurface
                            ),
                            cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                            modifier = Modifier.fillMaxWidth()
                        )
                    }
                    if (state.query.isNotEmpty()) {
                        IconButton(
                            onClick = { onQueryChange("") },
                            modifier = Modifier.size(32.dp)
                        ) {
                            Icon(
                                Icons.Default.Clear,
                                contentDescription = "清除",
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(18.dp)
                            )
                        }
                    }
                    IconButton(
                        onClick = onRefresh,
                        modifier = Modifier.size(32.dp)
                    ) {
                        Icon(
                            Icons.Default.Refresh,
                            contentDescription = "刷新",
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(19.dp)
                        )
                    }
                    IconButton(
                        onClick = { showSettings = true },
                        modifier = Modifier.size(32.dp)
                    ) {
                        Icon(
                            Icons.Default.Settings,
                            contentDescription = "设置",
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(19.dp)
                        )
                    }
                }

                Spacer(Modifier.height(8.dp))

                // 2. Quick Category Filter Pills
                LazyRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    contentPadding = PaddingValues(horizontal = 2.dp)
                ) {
                    items(FileCategory.entries) { cat ->
                        val selected = state.category == cat
                        FilterChip(
                            selected = selected,
                            onClick = { onCategoryChange(cat) },
                            label = {
                                Text(
                                    text = cat.label,
                                    fontSize = 12.sp,
                                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal
                                )
                            },
                            colors = FilterChipDefaults.filterChipColors(
                                selectedContainerColor = MaterialTheme.colorScheme.primary,
                                selectedLabelColor = MaterialTheme.colorScheme.onPrimary
                            ),
                            modifier = Modifier.height(32.dp)
                        )
                    }
                }

                // 2b. Offline Search History Autocomplete / Recent Search Chips
                if (state.historySuggestions.isNotEmpty()) {
                    Spacer(Modifier.height(6.dp))
                    LazyRow(
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        contentPadding = PaddingValues(horizontal = 2.dp)
                    ) {
                        item {
                            Text(
                                text = if (state.query.isEmpty()) "🕒 最近搜索" else "🕒 历史联想",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                        }
                        items(state.historySuggestions) { histQuery ->
                            FilterChip(
                                selected = state.query.isNotEmpty(),
                                onClick = { onSelectHistory(histQuery) },
                                label = {
                                    Text(
                                        text = histQuery,
                                        fontSize = 12.sp,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                },
                                colors = FilterChipDefaults.filterChipColors(
                                    selectedContainerColor = MaterialTheme.colorScheme.primaryContainer,
                                    selectedLabelColor = MaterialTheme.colorScheme.onPrimaryContainer
                                ),
                                modifier = Modifier.height(28.dp)
                            )
                        }
                    }
                }

                // 3. Status + Sort Switcher Strip
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(top = 6.dp, start = 4.dp, end = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Text(
                        text = "🔒 零联网 · 匹配 ${state.hits.size} / ${state.totalIndexedCount} 项",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                    Box {
                        TextButton(
                            onClick = { showSortMenu = true },
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 0.dp),
                            modifier = Modifier.height(26.dp)
                        ) {
                            Text(
                                text = "排序：${state.sortOrder.label} ▾",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.primary,
                                fontWeight = FontWeight.SemiBold
                            )
                        }
                        DropdownMenu(
                            expanded = showSortMenu,
                            onDismissRequest = { showSortMenu = false }
                        ) {
                            SortOrder.entries.forEach { order ->
                                DropdownMenuItem(
                                    text = {
                                        Text(
                                            text = if (order == state.sortOrder) "✓ ${order.label}" else order.label,
                                            fontWeight = if (order == state.sortOrder) FontWeight.SemiBold else FontWeight.Normal
                                        )
                                    },
                                    onClick = {
                                        showSortMenu = false
                                        onSortChange(order)
                                    }
                                )
                            }
                        }
                    }
                }
            }
        }

        if (state.isScanning) {
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth().height(2.dp))
        }

        // Optional Folder Scope Banner
        if (state.folderScope != null) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(MaterialTheme.colorScheme.primaryContainer)
                    .padding(horizontal = 14.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Text(
                    text = "📁 目录：${state.folderScope}",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onPrimaryContainer,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f)
                )
                TextButton(
                    onClick = onClearFolderScope,
                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 0.dp)
                ) {
                    Text("返回全部")
                }
            }
        }

        // 4. Virtualized File List (Newest First by Default)
        if (rows.isEmpty() && !state.isScanning) {
            Box(
                modifier = Modifier.fillMaxSize(),
                contentAlignment = Alignment.Center
            ) {
                Text(
                    text = "未找到匹配的文件\n试试拼音首字母或切换上方分类胶囊",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
            }
        } else {
            LazyColumn(
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(bottom = 24.dp)
            ) {
                items(
                    items = rows,
                    key = { row ->
                        when (row) {
                            is ListRow.SectionHeader -> "hdr_${row.title}"
                            is ListRow.Entry -> row.hit.item.path
                        }
                    }
                ) { row ->
                    when (row) {
                        is ListRow.SectionHeader -> SectionHeaderItem(row.title, row.count)
                        is ListRow.Entry -> FileRowItem(
                            hit = row.hit,
                            onClick = { onOpenFile(row.hit.item) },
                            onMoreClick = { selectedForMenu = row.hit.item }
                        )
                    }
                }
            }
        }
    }

    selectedForMenu?.let { item ->
        FileActionSheet(
            item = item,
            onDismiss = { selectedForMenu = null },
            onOpen = { onOpenFile(item) },
            onShare = { onShareFile(item) },
            onPreview = { previewItem = item },
            onViewFolder = { onViewFolder(item) },
            onCopyPath = { onCopyPath(item) },
            onCopyName = { onCopyName(item) },
            onRename = { newName -> onRenameFile(item, newName) },
            onDelete = { onDeleteFile(item) }
        )
    }

    previewItem?.let { item ->
        PreviewDialog(
            item = item,
            onDismiss = { previewItem = null }
        )
    }

    if (showSettings) {
        AlertDialog(
            onDismissRequest = { showSettings = false },
            title = { Text("⚙ 闪搜设置与高级语法") },
            text = {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState())
                ) {
                    // 1. Theme Switcher (System / Light / Dark)
                    Text(
                        text = "🎨 外观主题",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.primary
                    )
                    Spacer(Modifier.height(6.dp))
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        AppThemePref.entries.forEach { pref ->
                            val selected = state.themePref == pref
                            FilterChip(
                                selected = selected,
                                onClick = { onThemeChange(pref) },
                                label = { Text(pref.label, fontSize = 12.sp) },
                                colors = FilterChipDefaults.filterChipColors(
                                    selectedContainerColor = MaterialTheme.colorScheme.primary,
                                    selectedLabelColor = MaterialTheme.colorScheme.onPrimary
                                ),
                                modifier = Modifier.height(32.dp)
                            )
                        }
                    }

                    Spacer(Modifier.height(10.dp))

                    // 2. Noise Filter & Advanced Syntax Switches
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text("自动隐藏缩略图与缓存垃圾", fontWeight = FontWeight.Medium)
                            Text(
                                "首屏只展示你真正保存的文件",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                        }
                        Switch(
                            checked = state.hideNoise,
                            onCheckedChange = onToggleHideNoise
                        )
                    }
                    Spacer(Modifier.height(6.dp))
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text("启用高级搜索语法", fontWeight = FontWeight.Medium)
                            Text(
                                "支持 | 或、通配符、正则、大小与时间筛选",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                        }
                        Switch(
                            checked = state.enableAdvancedSyntax,
                            onCheckedChange = onToggleAdvancedSyntax
                        )
                    }

                    Spacer(Modifier.height(10.dp))
                    HorizontalDivider()
                    Spacer(Modifier.height(10.dp))

                    // 3. Interactive Advanced Syntax Tutorial (click any example to try!)
                    Text(
                        text = "📖 高级搜索语法教学（点击示例试用）",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.primary
                    )
                    Spacer(Modifier.height(6.dp))
                    val tips = listOf(
                        "或逻辑 |" to "pdf | docx",
                        "精确短语" to "\"工作 总结\"",
                        "通配符 * ?" to "2026*.pdf",
                        "正则表达式" to "regex:^.*\\.(png|jpg)$",
                        "扩展名筛选" to "ext:pdf;docx",
                        "修改时间" to "dm:7d",
                        "文件大小" to "size:1mb..50mb",
                        "路径与排除" to "path:weixin !tmp"
                    )
                    tips.forEach { (title, ex) ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(vertical = 3.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            Text(
                                text = title,
                                style = MaterialTheme.typography.bodySmall,
                                fontWeight = FontWeight.Medium
                            )
                            FilterChip(
                                selected = true,
                                onClick = {
                                    if (!state.enableAdvancedSyntax) onToggleAdvancedSyntax(true)
                                    showSettings = false
                                    onQueryChange(ex)
                                },
                                label = { Text(ex, fontSize = 11.sp) },
                                modifier = Modifier.height(26.dp)
                            )
                        }
                    }

                    Spacer(Modifier.height(10.dp))
                    Text(
                        text = "已索引：${state.totalIndexedCount} 项 · 扫描耗时：${state.lastScanMs} ms\n" +
                            "隐私承诺：仅本地存储权限，彻底零联网 · MIT 开源\n" +
                            "GitHub：github.com/liuccc6/FlashFind",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                    Spacer(Modifier.height(12.dp))
                    HorizontalDivider()
                    Spacer(Modifier.height(10.dp))
                    Text(
                        text = "💬 联系作者与赞赏支持",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.primary
                    )
                    Spacer(Modifier.height(10.dp))
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        Column(
                            modifier = Modifier.weight(1f),
                            horizontalAlignment = Alignment.CenterHorizontally
                        ) {
                            Image(
                                painter = painterResource(id = R.drawable.wechat_contact),
                                contentDescription = "微信联系作者",
                                contentScale = ContentScale.Fit,
                                modifier = Modifier
                                    .size(116.dp)
                                    .clip(RoundedCornerShape(10.dp))
                            )
                            Spacer(Modifier.height(4.dp))
                            Text("微信联系作者", fontSize = 12.sp, fontWeight = FontWeight.Medium)
                            Text("反馈 / 交流", fontSize = 10.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        Column(
                            modifier = Modifier.weight(1f),
                            horizontalAlignment = Alignment.CenterHorizontally
                        ) {
                            Image(
                                painter = painterResource(id = R.drawable.wechat_reward),
                                contentDescription = "请作者喝杯咖啡",
                                contentScale = ContentScale.Fit,
                                modifier = Modifier
                                    .size(116.dp)
                                    .clip(RoundedCornerShape(10.dp))
                            )
                            Spacer(Modifier.height(4.dp))
                            Text("请作者喝咖啡", fontSize = 12.sp, fontWeight = FontWeight.Medium)
                            Text("川 的赞赏码", fontSize = 10.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = { showSettings = false; onRefresh() }) { Text("重新全盘扫描") }
            },
            dismissButton = {
                TextButton(onClick = { showSettings = false }) { Text("关闭") }
            }
        )
    }
}

private fun buildGroupedRows(hits: List<SearchHit>): List<ListRow> {
    if (hits.isEmpty()) return emptyList()
    val now = System.currentTimeMillis()
    val buckets = linkedMapOf<TimeBucket, MutableList<SearchHit>>()
    for (h in hits) {
        val b = SearchEngine.bucketFor(h.item.modifiedMs, now)
        buckets.getOrPut(b) { ArrayList() }.add(h)
    }
    val out = ArrayList<ListRow>(hits.size + buckets.size)
    for ((bucket, list) in buckets) {
        out.add(ListRow.SectionHeader(bucket.title, list.size))
        for (h in list) {
            out.add(ListRow.Entry(h))
        }
    }
    return out
}

@Composable
private fun SectionHeaderItem(title: String, count: Int) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(MaterialTheme.colorScheme.background)
            .padding(horizontal = 16.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically
    ) {
        Text(
            text = title,
            style = MaterialTheme.typography.labelMedium,
            fontWeight = FontWeight.Bold,
            color = MaterialTheme.colorScheme.primary
        )
        Text(
            text = "$count 项",
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun FileRowItem(
    hit: SearchHit,
    onClick: () -> Unit,
    onMoreClick: () -> Unit
) {
    val item = hit.item
    val accentColor = MaterialTheme.colorScheme.primary

    val highlightedName = remember(item.name, hit.matchIndices, accentColor) {
        if (hit.matchIndices.isEmpty()) {
            buildAnnotatedString { append(item.name) }
        } else {
            val matchSet = hit.matchIndices.toHashSet()
            buildAnnotatedString {
                for (i in item.name.indices) {
                    if (i in matchSet) {
                        pushStyle(SpanStyle(color = accentColor, fontWeight = FontWeight.Bold))
                        append(item.name[i])
                        pop()
                    } else {
                        append(item.name[i])
                    }
                }
            }
        }
    }

    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(MaterialTheme.colorScheme.surface)
                .combinedClickable(
                    onClick = onClick,
                    onLongClick = onMoreClick
                )
                .padding(start = 14.dp, end = 6.dp, top = 10.dp, bottom = 10.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            FileThumbOrBadge(item)
            Spacer(Modifier.width(12.dp))

            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = highlightedName,
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = FontWeight.Medium,
                    color = MaterialTheme.colorScheme.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
                Spacer(Modifier.height(4.dp))
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    if (item.sourceBadge != null) {
                        Box(
                            modifier = Modifier
                                .clip(RoundedCornerShape(4.dp))
                                .background(badgeBgColor(item.sourceBadge))
                                .padding(horizontal = 5.dp, vertical = 1.dp)
                        ) {
                            Text(
                                text = item.sourceBadge,
                                fontSize = 10.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = badgeTextColor(item.sourceBadge)
                            )
                        }
                    }
                    Text(
                        text = "${FormatUtils.formatRelativeTime(item.modifiedMs)} · ${FormatUtils.formatSize(item.sizeBytes)}",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1
                    )
                }
                Spacer(Modifier.height(2.dp))
                Text(
                    text = item.relativePath.substringBeforeLast('/', ""),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.72f),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }

            IconButton(onClick = onMoreClick, modifier = Modifier.size(36.dp)) {
                Icon(
                    imageVector = Icons.Default.MoreVert,
                    contentDescription = "更多操作",
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(20.dp)
                )
            }
        }
        HorizontalDivider(
            thickness = 0.5.dp,
            color = MaterialTheme.colorScheme.outline.copy(alpha = 0.25f)
        )
    }
}

@Composable
private fun FileThumbOrBadge(item: FileItem) {
    val showThumb = item.category == FileCategory.IMAGE || item.category == FileCategory.VIDEO
    var thumb by remember(item.path) { mutableStateOf(if (showThumb) LocalThumbnailLoader.getCached(item.path) else null) }

    if (showThumb && thumb == null) {
        LaunchedEffect(item.path) {
            thumb = LocalThumbnailLoader.loadThumbnail(item.path, item.category == FileCategory.VIDEO)
        }
    }

    Box(
        modifier = Modifier
            .size(46.dp)
            .clip(RoundedCornerShape(10.dp))
            .background(categoryBgColor(item.category)),
        contentAlignment = Alignment.Center
    ) {
        if (thumb != null) {
            Image(
                bitmap = thumb!!.asImageBitmap(),
                contentDescription = null,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize()
            )
            if (item.category == FileCategory.VIDEO) {
                Box(
                    modifier = Modifier
                        .clip(RoundedCornerShape(4.dp))
                        .background(Color.Black.copy(alpha = 0.55f))
                        .padding(horizontal = 4.dp, vertical = 1.dp)
                ) {
                    Text("▶", color = Color.White, fontSize = 10.sp)
                }
            }
        } else {
            val label = item.extension.uppercase().take(4).ifEmpty { "FILE" }
            Text(
                text = label,
                color = categoryFgColor(item.category),
                fontSize = 11.sp,
                fontWeight = FontWeight.Bold
            )
        }
    }
}

private fun categoryBgColor(cat: FileCategory): Color = when (cat) {
    FileCategory.DOCUMENT -> Color(0xFFDBEAFE)
    FileCategory.IMAGE -> Color(0xFFD1FAE5)
    FileCategory.VIDEO -> Color(0xFFFEE2E2)
    FileCategory.AUDIO -> Color(0xFFEDE9FE)
    FileCategory.ARCHIVE -> Color(0xFFFEF3C7)
    FileCategory.APK -> Color(0xFFDCFCE7)
    else -> Color(0xFFE5E7EB)
}

private fun categoryFgColor(cat: FileCategory): Color = when (cat) {
    FileCategory.DOCUMENT -> Color(0xFF1D4ED8)
    FileCategory.IMAGE -> Color(0xFF047857)
    FileCategory.VIDEO -> Color(0xFFB91C1C)
    FileCategory.AUDIO -> Color(0xFF6D28D9)
    FileCategory.ARCHIVE -> Color(0xFFB45309)
    FileCategory.APK -> Color(0xFF15803D)
    else -> Color(0xFF374151)
}

private fun badgeBgColor(badge: String): Color = when (badge) {
    "微信" -> Color(0xFFDCFCE7)
    "QQ" -> Color(0xFFDBEAFE)
    "截图" -> Color(0xFFF3E8FF)
    "下载" -> Color(0xFFFEF3C7)
    else -> Color(0xFFE5E7EB)
}

private fun badgeTextColor(badge: String): Color = when (badge) {
    "微信" -> Color(0xFF15803D)
    "QQ" -> Color(0xFF1D4ED8)
    "截图" -> Color(0xFF7E22CE)
    "下载" -> Color(0xFFB45309)
    else -> Color(0xFF374151)
}
