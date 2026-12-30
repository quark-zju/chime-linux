package io.github.quarkzju.chime

import android.view.KeyEvent
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder

data class Frame(val pending: Boolean, val handled: Boolean, val commit: String,
                 val preedit: String, val candidates: List<String>)

enum class Scheme(val title: String, val example: String) {
    MICROSOFT("微软双拼", "nihk"), FULL("全拼", "nihao"),
    XIAOHE("小鹤双拼", "nihc"), ZIRANMA("自然码", "nihk")
}

// All operations, including close, belong to the same worker thread.
class Keyboard(root: File, app: String = "android.sandbox", scheme: Scheme? = Scheme.MICROSOFT) : AutoCloseable {
    private val buffer = ByteBuffer.allocateDirect(65536).order(ByteOrder.LITTLE_ENDIAN)
    private external fun event(code: Int, buffer: ByteBuffer): Int

    init {
        buffer.put(root.absolutePath.toByteArray()).put(0).put(app.toByteArray()).put(0)
        buffer.put(scheme?.name.orEmpty().toByteArray()).put(0)
        check(event(-1, buffer) == 0) { "无法加载输入法资源" }
    }

    fun context(left: String, right: String) {
        buffer.clear()
        buffer.put(left.replace('\u0000', ' ').toByteArray()).put(0)
        buffer.put(right.replace('\u0000', ' ').toByteArray()).put(0)
        check(event(-3, buffer) == 0)
    }

    fun send(code: Int): Frame? {
        val length = event(code, buffer)
        check(length >= 0) { "输入法调用失败" }
        if (length == 0) return null
        buffer.clear()
        buffer.limit(length)
        val pending = buffer.get().toInt() != 0
        val handled = buffer.get().toInt() != 0
        fun text(): String {
            val n = buffer.int
            require(n in 0..buffer.remaining())
            val limit = buffer.limit()
            buffer.limit(buffer.position() + n)
            val result = Charsets.UTF_8.decode(buffer).toString()
            buffer.limit(limit)
            return result
        }
        val commit = text()
        val preedit = text()
        val candidates = ArrayList<String>()
        while (buffer.hasRemaining()) candidates.add(text())
        return Frame(pending, handled, commit, preedit, candidates)
    }

    override fun close() { event(-2, buffer) }
}

// Executed by app_process over adb, with the same DEX and JNI library as the APK.
object Smoke {
    @JvmStatic fun main(args: Array<String>) {
        for (chinese in listOf(true, false)) for (alternate in listOf(true, false)) {
            val rows = Symbols.rows(chinese, alternate)
            check(rows.map { it.length } == listOf(10, if (alternate) 10 else 9, 7))
            check(rows.none { row -> row.any { it.isDigit() } })
            check(Symbols.spaceKeys(chinese, true, alternate) == if (chinese && alternate) "《》" else "<>")
        }
        check(Variants.forKey('d') == listOf("D", "ｄ", "Ｄ", "∂", "𝑑", "𝐝", "𝕕", "𝒹"))
        check(Variants.forKey('！') == listOf("!", "¡"))
        check(Variants.forKey('2') == listOf("２", "²", "₂", "②"))
        val keys = HardwareKeys()
        fun down(key: Int, char: Char = '\u0000', modified: Boolean = false,
                 editing: Boolean = false, english: Boolean = false, repeat: Int = 0) =
            keys.down(1, key, char.code, modified, repeat, english, editing)
        val shift = KeyEvent.KEYCODE_SHIFT_LEFT
        down(shift)
        check(keys.up(1, shift, false))
        down(shift)
        check(down(KeyEvent.KEYCODE_A, 'A') == "=A")
        check(!keys.up(1, shift, false))
        down(shift)
        down(shift, repeat = 1)
        check(!keys.up(1, shift, false))
        down(shift)
        check(!keys.up(1, shift, true))
        check(down(KeyEvent.KEYCODE_A, 'a', modified = true) == null)
        check(down(KeyEvent.KEYCODE_A, 'a', english = true) == null)
        check(down(KeyEvent.KEYCODE_A, 'a') == "a")
        check(down(KeyEvent.KEYCODE_1, '1') == null)
        check(down(KeyEvent.KEYCODE_1, '1', editing = true) == "1")
        check(down(KeyEvent.KEYCODE_EQUALS, '=') == "==")
        check(down(KeyEvent.KEYCODE_ENTER, modified = true, editing = true) == null)
        check(down(KeyEvent.KEYCODE_ENTER, editing = true) == "回车")
        check(down(KeyEvent.KEYCODE_SPACE, editing = true) == "空格")
        check(down(KeyEvent.KEYCODE_DEL, editing = true, repeat = 1) == "⌫")
        check(down(KeyEvent.KEYCODE_DPAD_RIGHT) == null)
        check(down(KeyEvent.KEYCODE_DPAD_RIGHT, editing = true) == "›")
        check(fieldMode(1, 0) == FieldMode.CHINESE)
        for (variation in listOf(0x80, 0x90, 0xe0)) check(fieldMode(1 or variation, 0) == FieldMode.DIRECT)
        check(fieldMode(1, android.view.inputmethod.EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING) == FieldMode.DIRECT)
        check(fieldMode(0x12, 0) == FieldMode.NUMBERS)
        val root = File(args.single())
        val notices = File(root, "notices/rust-licenses.txt").readText()
        val crates = crateNotices(notices)
        check(crates.isNotEmpty() && crates.size == notices.lineSequence().count { it.startsWith("https://crates.io/crates/") })
        System.load(File(root, "libchime.so").absolutePath)
        fun request(op: Int, json: String = "") = NativeSettings.request(
            root.absolutePath.toByteArray(), op, json.toByteArray()
        )?.decodeToString()
        val config = checkNotNull(request(1, """{"scheme":"microsoft","fuzzy":{"n_l":true}}"""))
        check(config.contains(""""scheme":"microsoft"""") && config.contains(""""n_l":true"""))
        check(request(0) == config)
        check(request(1, """{"fuzzy":{"n_l":false}}""") != null)
        check(request(3, "{}") == null)
        Keyboard(root, scheme = null).use { keyboard ->
            fun type(keys: String): Frame {
                var result: Frame? = null
                for (ch in keys) {
                    result = keyboard.send(ch.code)
                    Thread.sleep(80)
                }
                return checkNotNull(result)
            }
            for (key in "nihk") keyboard.send(key.code)
            check(keyboard.send(13)?.commit == "nihk")
            keyboard.context("", "") // Independent field, without Latin-to-Hanzi spacing.
            val short = checkNotNull(keyboard.send('n'.code))
            val grid = checkNotNull(keyboard.send(-4))
            check(grid.candidates.take(short.candidates.size) == short.candidates)
            check(grid.candidates.size > short.candidates.size)
            if (grid.pending) check(keyboard.send(-4 - grid.candidates.size)?.candidates?.isNotEmpty() == true)
            val pickedIndex = short.candidates.size
            check(keyboard.send(1000 + pickedIndex)?.commit == grid.candidates[pickedIndex])
            keyboard.context("", "")
            val page = type("nihk")
            check(keyboard.send('1'.code)?.commit == page.candidates.first())
            keyboard.context("早上好，", "")
            val first = type("nihk")
            check(first.pending && first.candidates.isNotEmpty())
            val deadline = System.nanoTime() + 5_000_000_000L
            var neural: Frame? = null
            while (neural == null && System.nanoTime() < deadline) {
                Thread.sleep(12)
                neural = keyboard.send(0)
            }
            check(neural?.candidates?.first() == "你好")
            check(keyboard.send(32)?.commit == "你好")
            val visible = type("nihk")
            val until = System.nanoTime() + 5_000_000_000L
            while (keyboard.send(0) == null) {
                check(System.nanoTime() < until)
                Thread.sleep(12)
            }
            check(keyboard.send(300)?.commit == visible.candidates.first())
            type("nihk")
            check(keyboard.send(','.code)?.commit == "你好，")
            val next = type("jntm")
            val picked = keyboard.send(256)
            check(picked?.commit == next.candidates.first())
            type("nih")
            check(keyboard.send(8)?.preedit?.isNotEmpty() == true)
            check(keyboard.send(27)?.preedit == "")
            check(keyboard.send(0) == null)
            type("jntmtmqi")
            check(keyboard.send(32)?.commit == "今天天气")
            val snapshot = checkNotNull(request(2))
            check(request(3, snapshot)?.contains("total_habits") == true)
            check(request(1, """{"scheme":"full"}""") != null)
            check(request(4) != null)
            type("nihao")
            check(keyboard.send(32)?.commit == "你好")
        }
        for (scheme in Scheme.values()) {
            Keyboard(root, scheme = scheme).use { keyboard ->
                for (key in scheme.example) keyboard.send(key.code)
                check(keyboard.send(32)?.commit == "你好") { scheme.title }
            }
        }
        println("JNI smoke passed")
    }
}
