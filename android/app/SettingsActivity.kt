package io.github.quarkzju.chime

import android.app.Activity
import android.app.AlertDialog
import android.content.ComponentName
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.WindowInsets
import android.view.inputmethod.InputMethodManager
import android.widget.*
import android.widget.LinearLayout.LayoutParams
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.util.concurrent.Executors

private enum class Page(val title: String, val glyph: String = "") {
    INPUT("设置", "settings"), ENABLE("启用", "keyboard"), ABOUT("关于", "info"),
    FORMAT("智能排版与标点"), EXPRESSIONS("表情与颜文字"), FUZZY("模糊音"),
    GUIDE("使用说明"), LICENSES("许可与第三方声明"), DOCUMENT("")
}

class SettingsActivity : Activity() {
    private val ui by lazy { SettingsUi(this) }
    private val ime by lazy { getSystemService(InputMethodManager::class.java) }
    private val prefs by lazy { getSharedPreferences("keyboard", MODE_PRIVATE) }
    private lateinit var root: LinearLayout
    private var config: JSONObject? = null
    private var loading = true
    private var page = Page.INPUT
    private var document = ""
    private val expanded = mutableSetOf("键盘模型")
    private var crateTexts: Map<String, String> = emptyMap()
    private var treeScroll = 0
    private var status = false to false
    private val titles = linkedMapOf(
        "notices/privacy.txt" to "隐私说明", "LICENSE" to "Chime 引擎与移植代码",
        "notices/dictionary.txt" to "基础词典 · core.imedict", "notices/model.txt" to "键盘模型与词表",
        "NOTICE" to "上游数据来源", "notices/third-party.txt" to "第三方组件",
        "notices/rust-std.txt" to "Rust 标准库", "notices/compiler-builtins.txt" to "compiler_builtins",
        "notices/rust-licenses.txt" to "Rust 依赖许可", "notices/apache-2.0.txt" to "Apache 2.0",
        "notices/cc-by-sa-4.0.txt" to "CC BY-SA 4.0"
    )

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // API 35+ enforces edge-to-edge. Older releases opt in explicitly.
        @Suppress("DEPRECATION")
        if (Build.VERSION.SDK_INT in 30..34) window.setDecorFitsSystemWindows(false)
        root = ui.column().apply {
            if (Build.VERSION.SDK_INT >= 30) setOnApplyWindowInsetsListener { v, insets ->
                val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.ime()
                    or WindowInsets.Type.displayCutout())
                v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
                insets
            }
        }
        setContentView(root)
        status = keyboardStatus()
        document = savedInstanceState?.getString("document").orEmpty()
        savedInstanceState?.getStringArrayList("expanded")?.let { expanded.clear(); expanded.addAll(it) }
        page = savedInstanceState?.getString("page")?.let { Page.valueOf(it) }
            ?: if (status.first) Page.INPUT else Page.ENABLE
        render()
        load()
    }

    override fun onSaveInstanceState(out: Bundle) {
        out.putString("page", page.name)
        out.putString("document", document)
        out.putStringArrayList("expanded", ArrayList(expanded))
        super.onSaveInstanceState(out)
    }

    private fun keyboardStatus(): Pair<Boolean, Boolean> {
        val enabled = ime.enabledInputMethodList.any { it.packageName == packageName }
        val selected = Settings.Secure.getString(contentResolver, Settings.Secure.DEFAULT_INPUT_METHOD)
        return enabled to (selected?.let { ComponentName.unflattenFromString(it)?.packageName } == packageName)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus && ::root.isInitialized) {
            val next = keyboardStatus()
            if (next != status) {
                status = next
                if (page == Page.ENABLE) render()
            }
        }
    }

    private fun toast(message: String) = Toast.makeText(this, message, Toast.LENGTH_LONG).show()

    // Serialize writes even when an activity is recreated during a file operation.
    private fun <T> runIo(error: String, task: () -> T, done: (T) -> Unit) {
        io.execute {
            val result = try { Result.success(task()) }
                catch (e: Exception) { Result.failure(e) }
                catch (e: LinkageError) { Result.failure(e) }
            runOnUiThread {
                if (!isDestroyed && !isFinishing) result.fold(done) {
                    toast(error)
                    if (config == null && loading) {
                        loading = false
                        render()
                    }
                }
            }
        }
    }

    private fun load(): Unit = runIo("无法读取设置", { NativeSettings.read(applicationContext) }) {
        config = it
        loading = false
        if (page != Page.ABOUT && page != Page.DOCUMENT && page != Page.LICENSES && page != Page.GUIDE) render()
    }

    private fun save(patch: JSONObject, redraw: Boolean = false) {
        // Apply to the local copy immediately so quickly reopening a page shows the new values.
        val current = config ?: return
        for (key in patch.keys()) {
            val nested = patch.optJSONObject(key)
            if (nested == null) current.put(key, patch.get(key))
            else for (sub in nested.keys()) current.getJSONObject(key).put(sub, nested.get(sub))
        }
        if (redraw) render()
        io.execute {
            try { NativeSettings.patch(applicationContext, patch) }
            catch (_: Exception) {
                runOnUiThread {
                    if (!isDestroyed) { toast("未能保存，正在重新读取设置"); load() }
                }
            }
        }
    }

    private fun go(next: Page) {
        if (page == Page.LICENSES) treeScroll = root.getChildAt(1).scrollY
        currentFocus?.let { ime.hideSoftInputFromWindow(it.windowToken, 0) }
        page = next
        render()
    }

    @Suppress("DEPRECATION", "OVERRIDE_DEPRECATION")
    override fun onBackPressed() {
        if (page.glyph.isNotEmpty()) super.onBackPressed() else backToParent()
    }

    private fun backToParent() {
        when (page) {
            Page.DOCUMENT -> go(if (document == "notices/privacy.txt") Page.ABOUT else Page.LICENSES)
            Page.GUIDE, Page.LICENSES -> go(Page.ABOUT)
            else -> go(Page.INPUT)
        }
    }

    private fun render(): Unit = with(ui) {
        root.removeAllViews()
        val tab = page.glyph.isNotEmpty()
        val heading = row().apply {
            setPadding(dp(if (tab) 22 else 6), dp(10), dp(18), dp(6))
            if (!tab) addView(icon("back").apply {
                setPadding(dp(12),dp(12),dp(12),dp(12))
                contentDescription = "返回"
                press { backToParent() }
            }, dp(48), dp(48))
            val title = when (page) {
                Page.INPUT -> "Chime"
                Page.ENABLE -> "启用 Chime"
                Page.DOCUMENT -> titles[document] ?: document.removePrefix("crate:")
                    .substringBefore(" — ").substringAfter("notices/mit-").removeSuffix(".txt")
                else -> page.title
            }
            addView(text(title, if (tab) 28 else 20, ink, true), LayoutParams(0, -2, 1f))
            if (page == Page.INPUT) addView(ImageView(this@SettingsActivity).apply {
                setImageDrawable(applicationInfo.loadIcon(packageManager))
            }, dp(40), dp(40))
        }
        root.addView(heading)
        val body = column().apply { setPadding(dp(16), 0, dp(16), dp(24)) }
        root.addView(ScrollView(this@SettingsActivity).apply {
            isVerticalScrollBarEnabled = false
            addView(body, -1, -2)
        }, LayoutParams(-1, 0, 1f))
        when (page) {
            Page.ENABLE -> enablePage(body)
            Page.ABOUT -> about(body)
            Page.GUIDE -> guide(body)
            Page.LICENSES -> {
                if (crateTexts.isEmpty()) runIo("许可索引读取失败", { readCrates() }) {
                    crateTexts = it
                    if (page == Page.LICENSES && it.isNotEmpty()) render()
                }
                licenseTree(body, expanded, crateTexts, ::showDocument)
                val scroll = body.parent as ScrollView
                scroll.post { scroll.scrollTo(0, treeScroll) }
            }
            Page.DOCUMENT -> {
                val path = document
                val content = text("", 15).apply {
                    setTextIsSelectable(true)
                    setLineSpacing(dp(4).toFloat(), 1f)
                    setPadding(dp(6), dp(12), dp(6), 0)
                }
                body.addView(content)
                runIo("文档读取失败", {
                    if (path.startsWith("crate:")) {
                        val index = crateTexts.ifEmpty { readCrates() }
                        index.getValue(path.removePrefix("crate:"))
                    } else assets.open(path).bufferedReader().use { it.readText() }
                }) {
                    content.text = it
                }
            }
            else -> config?.let { preferences(body, it) } ?: body.section("输入") {
                if (loading) item("正在读取设置…")
                else item("重新读取设置") {
                    loading = true
                    render()
                    load()
                }
            }
        }
        if (tab) root.addView(row().apply {
            setBackgroundColor(surface)
            for (dest in listOf(Page.INPUT, Page.ENABLE, Page.ABOUT)) {
                val selected = page == dest
                addView(column().apply {
                    gravity = Gravity.CENTER
                    isSelected = selected
                    setPadding(0, dp(10), 0, dp(8))
                    addView(icon(dest.glyph, if (selected) teal else quiet).apply {
                        if (selected) background = shape(tint)
                        setPadding(0, dp(4), 0, dp(4))
                    }, dp(64), dp(32))
                    addView(text(dest.title, 13, if (selected) teal else quiet, selected).apply {
                        gravity = Gravity.CENTER
                        setPadding(0, dp(3), 0, 0)
                    })
                    press { if (!selected) go(dest) }
                }, LayoutParams(0, -2, 1f))
            }
        })
    }

    private fun preferences(body: LinearLayout, data: JSONObject) = with(ui) {
        fun LinearLayout.option(key: String, title: String, detail: String) {
            toggle(title, data.getBoolean(key), detail = detail) { save(JSONObject().put(key, it)) }
        }
        when (page) {
            Page.INPUT -> {
                val scheme = Scheme.valueOf(data.getString("scheme").uppercase())
                body.section("输入") {
                    item("拼音方案", "keyboard", value = scheme.title) {
                        val schemes = Scheme.values()
                        AlertDialog.Builder(this@SettingsActivity).setTitle("拼音方案")
                            .setSingleChoiceItems(schemes.map { it.title }.toTypedArray(), scheme.ordinal) { dialog, index ->
                                dialog.dismiss()
                                save(JSONObject().put("scheme", schemes[index].name.lowercase()), true)
                            }.show()
                    }
                    toggle("按键振动", prefs.getBoolean("haptics", true), "vibrate") {
                        prefs.edit().putBoolean("haptics", it).apply()
                    }
                    item("智能排版与标点", "type") { go(Page.FORMAT) }
                    item("表情与颜文字", "face") { go(Page.EXPRESSIONS) }
                    item("模糊音", "wave") { go(Page.FUZZY) }
                }
                body.section("个人词库") {
                    item("导入个人词库", "import") { chooseFile(false) }
                    item("导出个人词库", "export") { chooseFile(true) }
                }
                trial(body, scheme)
            }
            Page.FORMAT -> body.section("智能输入") {
                option("pangu_spacing", "中英文自动空格", "在汉字与英文、数字之间留空格，如「使用 Rust 开发」")
                option("chinese_punctuation", "中文标点", "中文模式下使用全角标点")
                option("date_time_shortcuts", "日期与时间快捷输入", "输入 rq、sj 或 xq，查看日期、时间或星期")
                option("normalize_variants", "规范异形词", "例如将「部份」改为「部分」")
            }
            Page.EXPRESSIONS -> body.section("离线联想") {
                option("emoji_suggestions", "表情符号", "例如输入「笑哭」时联想 😂")
                option("kaomoji_suggestions", "颜文字", "例如输入「开心」时联想 ヽ(✿ﾟ▽ﾟ)ノ")
            }
            Page.FUZZY -> {
                val fuzzy = data.getJSONObject("fuzzy")
                val groups = mapOf("拼写兼容" to listOf("ue_ve"),
                    "声母" to listOf("z_zh", "c_ch", "s_sh", "n_l", "f_h", "r_l"),
                    "韵母" to listOf("an_ang", "en_eng", "in_ing", "ian_iang", "uan_uang"))
                for ((title, keys) in groups) body.section(title) {
                    keys.forEach { key ->
                        toggle(key.replace("_", "  ↔  "), fuzzy.getBoolean(key)) {
                            save(JSONObject().put("fuzzy", JSONObject().put(key, it)))
                        }
                    }
                }
                body.section("预设") {
                    item("恢复默认模糊音", end = null) {
                        val defaults = JSONObject()
                        groups.values.flatten().forEach { defaults.put(it, it == "ue_ve") }
                        save(JSONObject().put("fuzzy", defaults), true)
                    }
                }
            }
            else -> Unit
        }
    }

    private fun trial(body: LinearLayout, scheme: Scheme) = with(ui) {
        body.section("试打") {
            addView(EditText(this@SettingsActivity).apply {
                hint = "输入 ${scheme.example} 试试「你好」"
                textSize = 17f
                gravity = Gravity.TOP
                inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE
                setTextColor(ink)
                setHintTextColor(quiet)
                setPadding(dp(16), dp(14), dp(16), dp(14))
                background = null
                minLines = 3
                isSaveEnabled = false
            })
        }
    }

    private fun enablePage(body: LinearLayout) = with(ui) {
        body.section("系统键盘") {
            item("1　启用 Chime", value = if (status.first) "已启用" else "去启用",
                end = if (status.first) "check" else "external") {
                startActivity(Intent(Settings.ACTION_INPUT_METHOD_SETTINGS))
            }
            item("2　选择 Chime 拼音", value = if (status.second) "使用中" else "选择",
                end = if (status.second) "check" else "chevron") {
                ime.showInputMethodPicker()
            }
        }
        trial(body, NativeSettings.scheme)
        guide(body)
    }

    private fun guide(body: LinearLayout) = with(ui) {
        body.section("触屏键盘") {
            item("移动光标", detail = "未在拼写时，长按空格，再左右滑动。")
            item("切换键盘", detail = "轻点「中」或「En」切换语言，长按选择系统键盘。")
            item("选择候选词", detail = "点「▾」展开候选，上下滑动查看更多。点选提交所见的词，按空格最多等待 500 毫秒。")
            item("输入变体", detail = "未在拼写时，长按字母、数字或符号，在数字栏选取变体。例如长按 d 可输入 D、ｄ 或 ∂。")
            item("切换符号", detail = "点「123」打开符号页，点「⇄」翻页。")
        }
        body.section("实体键盘") {
            item("USB 或蓝牙键盘", detail = "单击 Shift 切换中英文。拼写时用数字键选词，方向键或 Page Up / Down 翻页，Enter 提交原始拼写，Esc 取消。")
        }
    }

    private fun readCrates() = assets.open("notices/rust-licenses.txt").bufferedReader().use {
        crateNotices(it.readText())
    }

    private fun showDocument(file: String) {
        document = file
        go(Page.DOCUMENT)
    }

    private fun about(body: LinearLayout) = with(ui) {
        body.addView(column().apply {
            gravity = Gravity.CENTER
            setPadding(0, dp(12), 0, dp(10))
            addView(ImageView(this@SettingsActivity).apply {
                setImageDrawable(applicationInfo.loadIcon(packageManager))
            }, dp(76), dp(76))
            addView(text("Chime 拼音", 22, ink, true).apply {
                gravity = Gravity.CENTER
                setPadding(0, dp(10), 0, dp(4))
            })
            val version = packageManager.getPackageInfo(packageName, 0).versionName
            addView(text("Android $version  ·  本地离线输入", 14, quiet).apply {
                gravity = Gravity.CENTER
            })
        })
        body.section("帮助") {
            item("使用说明", "keyboard") { go(Page.GUIDE) }
            item("隐私说明", "shield") { showDocument("notices/privacy.txt") }
            item("许可与第三方声明", "book") { go(Page.LICENSES) }
        }
        body.section("项目") {
            fun link(title: String, path: String) {
                item(title, "code", end = "external") {
                    try { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("https://github.com/$path"))) }
                    catch (_: android.content.ActivityNotFoundException) { toast("未找到浏览器") }
                }
            }
            link("GitHub 项目", "quark-zju/chime-linux")
            link("反馈问题", "quark-zju/chime-linux/issues")
            link("上游 Chime", "tyrchen/chime")
        }
        body.addView(text("基于 tyrchen/chime 的非官方 Android 移植", 13, quiet).apply {
            gravity = Gravity.CENTER
            setPadding(0, dp(20), 0, 0)
        })
    }

    private fun chooseFile(export: Boolean) {
        if (!export) {
            startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = "*/*"
            }, IMPORT)
            return
        }
        AlertDialog.Builder(this).setTitle("导出个人词库")
            .setMessage("文件包含个人用词、相邻词和应用偏好等学习记录。请保存在可信位置。")
            .setNegativeButton("取消", null).setPositiveButton("选择位置") { _, _ ->
                startActivityForResult(Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    type = "application/octet-stream"
                    putExtra(Intent.EXTRA_TITLE, "Chime.chimesync")
                }, EXPORT)
            }.show()
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (resultCode != RESULT_OK) return
        val uri = data?.data ?: return
        if (uri.scheme != "content") return toast("请选择系统文件管理器中的文件")
        when (requestCode) {
            EXPORT -> runIo("导出失败，请检查存储位置与空间", {
                val snapshot = NativeSettings.export(applicationContext)
                checkNotNull(contentResolver.openOutputStream(uri, "wt")).use { it.write(snapshot) }
            }) { toast("已导出个人词库") }
            IMPORT -> AlertDialog.Builder(this).setTitle("合并个人词库？")
                .setMessage("将 .chimesync 文件中的学习记录与本机词库合并。只导入可信来源的文件，建议先导出备份。")
                .setNegativeButton("取消", null)
                .setPositiveButton("合并") { _, _ -> importFile(uri) }.show()
        }
    }

    private fun importFile(uri: Uri) = runIo("导入失败，请选择有效的 .chimesync 文件（最大 16 MiB）", {
        val output = ByteArrayOutputStream()
        checkNotNull(contentResolver.openInputStream(uri)).use { input ->
            val buf = ByteArray(8192)
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                require(output.size() + n <= 16 * 1024 * 1024)
                output.write(buf, 0, n)
            }
        }
        NativeSettings.merge(applicationContext, output.toByteArray())
    }) { report -> toast("合并完成，个人词库共 ${report.getInt("total_habits")} 条") }

    private companion object {
        val io = Executors.newSingleThreadExecutor()
        const val IMPORT = 1
        const val EXPORT = 2
    }
}
