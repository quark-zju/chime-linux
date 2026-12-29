package io.github.quarkzju.chime

import android.content.res.Configuration
import android.inputmethodservice.InputMethodService
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import java.io.File

class ChimeService : InputMethodService() {
    private val main = Handler(Looper.getMainLooper())
    private val thread = HandlerThread("chime-input")
    private lateinit var worker: Handler
    private var panel: Panel? = null
    private var candidates: Panel? = null
    private val hardware = HardwareKeys()
    private val consumed = mutableSetOf<Pair<Int, Int>>()
    private val deferred = mutableSetOf<Pair<Int, Int>>()
    private var english = false
    private var started = false
    private var queued = 0
    private var visible: Frame? = null
    private var visibleVersion = 0L
    // isInputViewShown can be true for a candidates-only IME window.
    // Route frames by the actual soft input view lifecycle instead.
    private var softInputActive = false
    private var candidateWindow = false
    @Volatile private var epoch = 0L
    private var direct = true
    private var active = false

    // Accessed only by the input worker, including native open and close.
    private var keyboard: Keyboard? = null
    private var revision = 0L
    private var beforeRefresh = -1L
    private var composing = false
    private var poll: Runnable? = null
    private var reloadPending = false

    override fun onCreate() {
        super.onCreate()
        thread.start()
        worker = Handler(thread.looper)
        NativeSettings.onChanged = {
            worker.post {
                reloadPending = true
                reloadWhenIdle()
            }
        }
    }

    private fun reloadWhenIdle() {
        if (!reloadPending || composing) return
        reloadPending = false
        try {
            if (keyboard != null) NativeSettings.reload(this)
            main.post { panel?.refreshScheme() }
        } catch (_: IllegalStateException) {
            main.post { android.widget.Toast.makeText(this, "设置将在下次打开键盘时生效", 0).show() }
        }
    }

    override fun onEvaluateFullscreenMode() = false

    override fun onCreateInputView(): View = Panel(this, ::tap).also { view ->
        panel = view
        view.requestCandidates = { offset -> requestGrid(view, offset) }
        view.resumeCandidates = {
            val version = visibleVersion
            worker.post {
                if (version == revision) poll?.let { worker.removeCallbacks(it); worker.post(it) }
            }
        }
    }

    private fun requestGrid(view: Panel, offset: Int) {
        val id = epoch
        val expected = visibleVersion
        worker.post {
            if (id != epoch || !composing) return@post
            // A refresh may have been posted while the expand button was pressed.
            if (expected != revision && !(offset == 0 && expected == beforeRefresh)) return@post
            val version = revision
            val page = keyboard?.send(-4 - offset) ?: return@post
            // Freeze the order, not inference. Space can still consume the reply.
            if (offset == 0) poll?.let { worker.removeCallbacks(it) }
            main.post {
                if (epoch == id && visibleVersion == version && softInputActive && panel === view) {
                    view.appendCandidates(offset, page) { index ->
                        if (epoch == id) enqueue(1000 + index, "", version)
                    }
                } else if (offset == 0 && epoch == id) view.resumeCandidates?.invoke()
            }
        }
    }

    override fun onCreateCandidatesView(): View =
        Panel(this, ::tap, candidatesOnly = true).also { candidates = it }

    override fun onStartInput(info: EditorInfo?, restarting: Boolean) {
        endSession()
        super.onStartInput(info, restarting)
        direct = fieldMode(info?.inputType ?: 0, info?.imeOptions ?: 0) != FieldMode.CHINESE
        active = info != null
        english = direct
        // Warm up on focus instead of blocking the first physical keystroke.
        if (resources.configuration.keyboard == Configuration.KEYBOARD_QWERTY) ensureEngine()
    }

    override fun onStartInputView(info: EditorInfo?, restarting: Boolean) {
        super.onStartInputView(info, restarting)
        softInputActive = true
        showCandidates(false)
        val mode = fieldMode(info?.inputType ?: 0, info?.imeOptions ?: 0)
        val options = info?.imeOptions ?: 0
        val enter = if (options and EditorInfo.IME_FLAG_NO_ENTER_ACTION != 0) "↵"
        else when (options and EditorInfo.IME_MASK_ACTION) {
            EditorInfo.IME_ACTION_GO -> "前往"
            EditorInfo.IME_ACTION_SEARCH -> "搜索"
            EditorInfo.IME_ACTION_SEND -> "发送"
            EditorInfo.IME_ACTION_NEXT -> "下一项"
            EditorInfo.IME_ACTION_DONE -> "完成"
            else -> "↵"
        }
        panel?.reset(direct, mode == FieldMode.NUMBERS, enter, english)
        visible?.let { render(it, visibleVersion, false) }
        ensureEngine()
    }

    // A hardware keyboard may never start an input view. Load only on demand.
    private fun ensureEngine() {
        if (started || direct || !active) return
        started = true
        val id = epoch
        val info = currentInputEditorInfo
        val app = info?.packageName.orEmpty()
        // Bind context to this connection only. Never read protected fields.
        val connection = currentInputConnection
        worker.post {
            if (epoch != id) return@post
            try {
                System.loadLibrary("chime")
                val dir = resourcesDirectory()
                if (epoch != id) return@post
                NativeSettings.read(this)
                val engine = Keyboard(dir, app, scheme = null)
                main.post { if (epoch == id) panel?.refreshScheme() }
                keyboard = engine
                if (epoch == id && connection != null) {
                    val left = connection.getTextBeforeCursor(128, 0)?.toString().orEmpty().takeLast(128)
                    val right = connection.getTextAfterCursor(32, 0)?.toString().orEmpty().take(32)
                    if (epoch == id) engine.context(left, right)
                }
            } catch (e: Exception) {
                fallback(id)
            } catch (e: LinkageError) {
                fallback(id)
            }
        }
    }

    private fun resourcesDirectory(): File {
        val dir = File(filesDir, "keyboard")
        for (path in listOf("core.imedict", "neural/config.json", "neural/vocab.json",
                "neural/token_pinyin.json", "neural/model.safetensors")) {
            val dest = File(dir, path)
            if (dest.isFile && dest.length() == assets.openFd(path).use { it.length }) continue
            dest.parentFile!!.mkdirs()
            val tmp = File(dest.parentFile, dest.name + ".tmp")
            assets.open(path).use { input -> tmp.outputStream().use { input.copyTo(it) } }
            check(tmp.renameTo(dest))
        }
        return dir
    }

    private fun fallback(id: Long) {
        keyboard?.close()
        keyboard = null
        main.post {
            if (id == epoch) {
                direct = true
                panel?.reset(true, false, "↵")
                android.widget.Toast.makeText(this, "Chime 加载失败，已切换到直接输入", 1).show()
            }
        }
    }

    private fun stopPolling() {
        poll?.let { worker.removeCallbacks(it) }
        poll = null
    }

    private fun endSession() {
        active = false
        epoch++
        hardware.reset()
        consumed.clear()
        deferred.clear()
        visible = null
        queued = 0
        started = false
        showCandidates(false)
        candidates?.showFrame(null) {}
        worker.post {
            stopPolling()
            keyboard?.close()
            keyboard = null
            composing = false
            revision++
        }
    }

    override fun onFinishInputView(finishingInput: Boolean) {
        softInputActive = false
        panel?.showFrame(null) {}
        super.onFinishInputView(finishingInput)
    }

    override fun onFinishCandidatesView(finishingInput: Boolean) {
        candidateWindow = false
        super.onFinishCandidatesView(finishingInput)
    }

    override fun onFinishInput() {
        endSession()
        super.onFinishInput()
    }

    override fun onDestroy() {
        endSession()
        NativeSettings.onChanged = null
        thread.quitSafely()
        super.onDestroy()
    }

    private fun showCandidates(show: Boolean) {
        if (candidateWindow == show) return
        candidateWindow = show
        setCandidatesViewShown(show)
    }

    private fun render(frame: Frame, version: Long, refresh: Boolean) {
        visible = frame.takeIf { it.preedit.isNotEmpty() }
        visibleVersion = version
        val id = epoch
        val select: (Int) -> Unit = { index ->
            if (epoch == id) enqueue(256 + index, "", version)
        }
        if (softInputActive) {
            panel?.showFrame(frame, refresh, select)
        } else {
            showCandidates(visible != null)
            candidates?.showFrame(frame, refresh, select)
        }
    }

    // Queue editor actions behind a pending commit, including its main-thread
    // delivery. Never block the UI thread or replay into a different editor.
    private fun ordered(action: () -> Unit) {
        val id = epoch
        queued++
        worker.post {
            if (id != epoch) return@post
            action()
            main.post { if (id == epoch) queued-- }
        }
    }

    private fun forwardAfterCommit(event: KeyEvent) {
        val copy = KeyEvent(event)
        val id = epoch
        ordered { main.post { if (epoch == id) currentInputConnection?.sendKeyEvent(copy) } }
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (keyCode == KeyEvent.KEYCODE_BACK && panel?.closeGrid() == true) {
            consumed.add(event.deviceId to keyCode)
            return true
        }
        if (!active || direct || event.isSystem) {
            hardware.reset()
            return super.onKeyDown(keyCode, event)
        }
        val key = event.deviceId to keyCode
        val editing = visible != null || queued > 0
        if (key in deferred) {
            forwardAfterCommit(event)
            return true
        }
        val name = hardware.down(event.deviceId, keyCode, event.unicodeChar,
            event.isCtrlPressed || event.isAltPressed || event.isMetaPressed || event.isFunctionPressed,
            event.repeatCount, english, editing)
        if (name == null) {
            // Keep a whole shortcut (including modifiers) behind a queued Space.
            val modifier = KeyEvent.isModifierKey(keyCode)
            if (!modifier && editing && !english) tap("取消")
            if (queued > 0) {
                deferred.add(key)
                forwardAfterCommit(event)
                return true
            }
            return super.onKeyDown(keyCode, event)
        }
        consumed.add(key)
        ensureEngine()
        val digit = name.singleOrNull()?.digitToIntOrNull()
        if (digit != null && digit > 0 && queued == 0 && digit <= (visible?.candidates?.size ?: 0)) {
            enqueue(256 + (digit - 1), name, visibleVersion)
        } else {
            tap(name)
        }
        return true
    }

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean {
        val key = event.deviceId to keyCode
        if (active && !direct && hardware.up(event.deviceId, keyCode, event.isCanceled)) {
            tap("切换")
            if (!softInputActive) android.widget.Toast.makeText(this, if (english) "En" else "中", 0).show()
        }
        if (deferred.remove(key)) {
            consumed.remove(key)
            forwardAfterCommit(event)
            return true
        }
        return consumed.remove(key) || super.onKeyUp(keyCode, event)
    }

    private fun tap(name: String) {
        // The picker belongs to the IME window and needs no editor connection.
        // Cancelling it can temporarily leave the view without an active session.
        if (name == "键盘") {
            getSystemService(InputMethodManager::class.java).showInputMethodPicker()
            return
        }
        if (!active) return
        if (name == "切换") {
            english = !english
            if (softInputActive) panel?.setEnglish(english)
            if (visible == null && queued == 0) return
        }
        if (name == "左移" || name == "右移") {
            if (!direct) sendDownUpKeyEvents(if (name == "左移") KeyEvent.KEYCODE_DPAD_LEFT else KeyEvent.KEYCODE_DPAD_RIGHT)
            return
        }
        if (direct) {
            emitLiteral(name)
            return
        }
        val code = when (name) {
            "空格", "切换" -> 32
            "回车" -> 13
            "⌫" -> 8
            "取消" -> 27
            "‹" -> 270
            "›" -> 271
            else -> if (name.startsWith("=")) 32 else name.single().code
        }
        enqueue(code, name, null)
    }

    private fun enqueue(code: Int, name: String, expected: Long?) {
        val id = epoch
        ordered {
            // Only a neural refresh may intervene between touch and selection.
            val previous = expected != null && revision != expected
            if (previous && (code !in 256..264 || expected != beforeRefresh || revision != beforeRefresh + 1)) return@ordered
            val engine = keyboard
            val literal = name.startsWith("=")
            if (engine == null || (!composing && (literal || name == "切换" || (code == 8 || code == 13 || code == 32)))) {
                main.post { if (epoch == id) emitLiteral(name) }
                return@ordered
            }
            stopPolling()
            val frame = engine.send(if (previous) 300 + (code - 256) else code) ?: return@ordered
            publish(id, frame, if (literal || !frame.handled) name else "")
        }
    }

    private fun publish(id: Long, frame: Frame, after: String, refresh: Boolean = false) {
        beforeRefresh = if (refresh) revision else -1L
        val version = ++revision
        composing = frame.preedit.isNotEmpty()
        reloadWhenIdle()
        main.post {
            if (epoch != id) return@post
            if (frame.commit.isNotEmpty()) currentInputConnection?.commitText(frame.commit, 1)
            if (after.isNotEmpty()) emitLiteral(after)
            render(frame, version, refresh)
        }
        if (frame.pending) {
            val deadline = android.os.SystemClock.uptimeMillis() + 5000
            val update = object : Runnable {
                override fun run() {
                    if (epoch != id || version != revision) return
                    val next = keyboard?.send(0)
                    if (next != null) publish(id, next, "", refresh = true)
                    else if (android.os.SystemClock.uptimeMillis() < deadline) worker.postDelayed(this, 16)
                }
            }
            poll = update
            worker.postDelayed(update, 16)
        }
    }

    private fun emitLiteral(name: String) {
        val connection = currentInputConnection ?: return
        when (name) {
            "切换", "取消", "‹", "›", "" -> return
            "空格" -> connection.commitText(" ", 1)
            "⌫" -> {
                if (direct) sendDownUpKeyEvents(KeyEvent.KEYCODE_DEL)
                else if (!connection.getSelectedText(0).isNullOrEmpty()) connection.commitText("", 1)
                else if (!connection.deleteSurroundingTextInCodePoints(1, 0)) sendDownUpKeyEvents(KeyEvent.KEYCODE_DEL)
            }
            "回车" -> if (!sendDefaultEditorAction(true)) sendDownUpKeyEvents(KeyEvent.KEYCODE_ENTER)
            else -> connection.commitText(name.removePrefix("="), 1)
        }
    }
}

internal enum class FieldMode { CHINESE, DIRECT, NUMBERS }

internal fun fieldMode(type: Int, options: Int): FieldMode {
    val kind = type and InputType.TYPE_MASK_CLASS
    if (kind == InputType.TYPE_CLASS_NUMBER || kind == InputType.TYPE_CLASS_PHONE ||
        kind == InputType.TYPE_CLASS_DATETIME) return FieldMode.NUMBERS
    if (kind != InputType.TYPE_CLASS_TEXT ||
        (options and EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING) != 0) return FieldMode.DIRECT
    return when (type and InputType.TYPE_MASK_VARIATION) {
        InputType.TYPE_TEXT_VARIATION_PASSWORD,
        InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD,
        InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD -> FieldMode.DIRECT
        else -> FieldMode.CHINESE
    }
}
