package io.github.quarkzju.chime

import android.view.View
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams

// Crate headings are followed by their crates.io URL. Slice on that pair so a
// heading in a license body cannot accidentally start another component.
internal fun crateNotices(source: String): Map<String, String> {
    val entries = Regex("""(?m)^([^\n]+ — [^\n]+)\nhttps://crates\.io/crates/""")
        .findAll(source).toList()
    return entries.mapIndexed { i, entry ->
        val end = entries.getOrNull(i + 1)?.range?.first ?: source.length
        entry.groupValues[1] to source.substring(entry.range.first, end).trim()
    }.toMap()
}

internal fun SettingsUi.licenseTree(body: LinearLayout, expanded: MutableSet<String>,
                                    packages: Map<String, String>, open: (String) -> Unit) {
    val apache = "notices/apache-2.0.txt"
    val chime = "MITNC-1.0" to "LICENSE"
    val apache2 = "Apache 2.0" to apache

    fun LinearLayout.component(title: String, role: String, vararg links: Pair<String, String>) {
        val node = column().apply {
            setPadding(dp(14), dp(10), dp(8), dp(6))
            addView(text(title, 16, ink, true))
            if (role.isNotBlank()) addView(text(role, 14, quiet))
            for ((label, file) in links) addView(text("$label  ›", 14, teal, true).apply {
                setPadding(0, dp(9), dp(4), dp(9))
                minimumHeight = dp(44)
                press { open(file) }
            })
        }
        addView(row().apply {
            addView(View(body.context).apply { setBackgroundColor(line) },
                LayoutParams(dp(2), -1).apply { marginStart = dp(25) })
            addView(node, LayoutParams(0, -2, 1f))
        })
    }

    fun LinearLayout.branch(title: String, glyph: String, why: String, build: LinearLayout.() -> Unit) {
        val leaves = column()
        val arrow = icon("chevron")
        fun update() {
            val show = title in expanded
            if (show && leaves.childCount == 0) leaves.build()
            leaves.visibility = if (show) View.VISIBLE else View.GONE
            arrow.rotation = if (show) 90f else 0f
            arrow.contentDescription = if (show) "收起" else "展开"
        }
        item(title, glyph, why, custom = arrow) {
            if (!expanded.add(title)) expanded.remove(title)
            update()
        }
        addView(leaves)
        update()
    }

    body.section("Chime Android  ·  组件与来源") {
        branch("输入引擎", "keyboard", "拼音解码、上下文与候选排序") {
            component("Chime · Tian Chen", "复用上游 Rust 引擎，移植键盘和本地推理。", chime)
        }
        branch("键盘模型", "wave", "BI-12L r2 · 设备端推理") {
            component("Chime BI-12L", "拼音约束下生成整句候选。APK 携带量化权重，不包含完整教师模型。",
                chime, "模型来源与授权说明" to "notices/model.txt")
            component("Qwen3-14B-Base", "阿里云通义千问团队。模型配置中标注的蒸馏教师。", apache2)
            component("Qwen3-0.6B-Base", "上游 NOTICE 列出的权重和词表来源。", apache2)
        }
        branch("基础词典", "book", "core.imedict · 生成首批候选") {
            component("Chime 编译词典", "以下来源依据上游声明列出，各自适用原许可。",
                "词典来源说明" to "notices/dictionary.txt", "原始 NOTICE" to "NOTICE")
            component("mozillazg", "汉字与词组的拼音数据和转换工具。", "pinyin-data · MIT" to "notices/mit-pinyin-data.txt",
                "phrase-pinyin-data · MIT" to "notices/mit-phrase-pinyin-data.txt",
                "rust-pinyin · MIT" to "notices/mit-rust-pinyin.txt")
            component("wordfreq · Robyn Speer", "提供多语种词频参考。",
                "数据 · CC BY-SA 4.0" to "notices/cc-by-sa-4.0.txt", "代码 · Apache 2.0" to apache)
            component("结巴分词", "词频表来源。", "jieba · MIT" to "notices/mit-jieba.txt",
                "jieba-rs · MIT" to "notices/mit-jieba-rs.txt")
        }
        branch("运行时与工具", "code", "Android 界面、数据存储和构建") {
            component("Rust 标准库", "为引擎提供集合、内存管理和线程支持。",
                "Apache 2.0 / MIT" to "notices/rust-std.txt")
            component("compiler_builtins", "提供 ARM64 原子操作等编译器运行时支持。",
                "MIT、Apache 2.0 与 LLVM 例外等" to "notices/compiler-builtins.txt")
            component("Kotlin 标准库 · JetBrains", "支持 Android 输入法服务和设置界面。", apache2)
            component("SQLite", "在本地保存个人词库和学习记录。", "公有领域与组件声明" to "notices/third-party.txt")
            component("Android SDK / NDK", "构建应用、连接 Kotlin 与 Rust 并打包 APK。仅列构建用途。")
        }
        branch("Rust 依赖", "settings", "按软件包查看版权和许可") {
            for (header in packages.keys) {
                component(header.substringBefore(" — "), "", header.substringAfter(" — ") to "crate:$header")
            }
            component("完整清单", "", "Cargo 依赖许可" to "notices/rust-licenses.txt")
        }
    }
}
