package io.github.quarkzju.chime

import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.StateListDrawable
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.WindowInsets
import android.widget.*

internal class Panel(context: Context, private val tap: (String) -> Unit,
                     private val candidatesOnly: Boolean = false) : LinearLayout(context) {
    private val preferences = context.getSharedPreferences("keyboard", Context.MODE_PRIVATE)
    private val teal = Color.rgb(0, 103, 95)
    private val ink = Color.rgb(24, 44, 54)
    private val mist = Color.rgb(228, 237, 239)
    private val keys = LinearLayout(context).apply { orientation = VERTICAL }
    private val preedit = label(15)
    private val choices: android.view.ViewGroup = if (candidatesOnly) row() else CandidateFlow(context, false)
    private val paged = if (candidatesOnly) HorizontalScrollView(context).apply { addView(choices) } else null
    private val deck = FrameLayout(context)
    private var expanded: ScrollView? = null
    var requestCandidates: ((Int) -> Unit)? = null
    var resumeCandidates: (() -> Unit)? = null
    private var touchingChoices = false
    private var deferredRefresh: (() -> Unit)? = null
    private val strip = object : FrameLayout(context) {
        init { addView(paged ?: choices, -1, -1) }
        override fun dispatchTouchEvent(event: MotionEvent): Boolean {
            if (event.actionMasked == MotionEvent.ACTION_DOWN) touchingChoices = true
            val handled = super.dispatchTouchEvent(event)
            if (!handled || event.actionMasked == MotionEvent.ACTION_UP || event.actionMasked == MotionEvent.ACTION_CANCEL) {
                touchingChoices = false
                post { if (!touchingChoices) deferredRefresh?.invoke() }
            }
            return handled
        }
    }
    private val bar = row()
    private var variantsVisible = false
    private var symbols = false
    private var shifted = false
    private var alternate = false
    private var composing = false
    private var shiftKey: TextView? = null
    private var microsoft = false
    private var chinesePunctuation = true

    private fun updateShiftKey() {
        shiftKey?.apply {
            text = if (microsoft && composing && !latin) ";" else "⇧"
            contentDescription = if (text == ";") "分号" else "大写"
        }
    }
    private var direct = false
    private var latin = false
    private var action = "换行"
    private val compact get() = resources.configuration.screenHeightDp < 500
    private fun dp(value: Int) = (value * resources.displayMetrics.density).toInt()
    private fun row() = LinearLayout(context).apply { gravity = Gravity.CENTER }
    private fun label(size: Int) = TextView(context).apply {
        textSize = size.toFloat()
        gravity = Gravity.CENTER
        setSingleLine()
        setTextColor(ink)
    }

    init {
        orientation = VERTICAL
        setBackgroundColor(mist)
        preedit.gravity = Gravity.CENTER_VERTICAL or Gravity.START
        preedit.setPadding(dp(10), 0, dp(10), 0)
        addView(preedit, -1, dp(if (compact) 18 else 24))
        addView(bar, -1, dp(if (compact) 36 else 46))
        if (!candidatesOnly) {
            deck.addView(keys, -1, -2)
            addView(deck, -1, 4 * dp(if (compact) 39 else 53))
        }
        setPadding(dp(2), 0, dp(2), dp(4))
        if (android.os.Build.VERSION.SDK_INT >= 30) {
            setOnApplyWindowInsetsListener { view, insets ->
                // Android 15 can draw the IME behind the navigation buttons.
                val nav = (view.rootWindowInsets ?: insets).getInsets(WindowInsets.Type.navigationBars())
                view.setPadding(dp(2) + nav.left, 0, dp(2) + nav.right, dp(4) + nav.bottom)
                insets
            }
        }
        if (!candidatesOnly) reset(false, false, "换行")
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        val down = event.actionMasked == MotionEvent.ACTION_DOWN ||
            event.actionMasked == MotionEvent.ACTION_POINTER_DOWN
        val handled = super.dispatchTouchEvent(event)
        if (down && handled && preferences.getBoolean("haptics", true)) {
            performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
        }
        return handled
    }

    fun reset(privateField: Boolean, numbers: Boolean, enter: String, english: Boolean = false) {
        microsoft = NativeSettings.scheme == Scheme.MICROSOFT
        chinesePunctuation = NativeSettings.chinesePunctuation
        direct = privateField
        latin = privateField || english
        symbols = numbers
        shifted = false
        alternate = false
        action = enter
        showFrame(null) {}
        layoutKeys()
    }

    fun refreshScheme() {
        microsoft = NativeSettings.scheme == Scheme.MICROSOFT
        if (chinesePunctuation != NativeSettings.chinesePunctuation) {
            chinesePunctuation = NativeSettings.chinesePunctuation
            layoutKeys()
        }
        if (!composing) showFrame(null) {}
    }

    fun showFrame(frame: Frame?, refresh: Boolean = false, select: (Int) -> Unit) {
        // Keep the pressed view alive until Android delivers its click.
        if (refresh && touchingChoices) {
            deferredRefresh = { showFrame(frame, select = select) }
            return
        }
        closeGrid()
        deferredRefresh = null
        variantsVisible = false
        composing = !frame?.preedit.isNullOrEmpty()
        updateShiftKey()
        preedit.text = when {
            composing -> frame?.preedit
            direct -> "直接输入"
            latin -> "English"
            else -> NativeSettings.scheme.title
        }
        choices.removeAllViews()
        bar.removeAllViews()
        if (composing) {
            frame?.candidates?.forEachIndexed { index, text ->
                choices.addView(label(20).apply {
                    this.text = if (candidatesOnly) "${index + 1} $text" else text
                    ellipsize = android.text.TextUtils.TruncateAt.END
                    setPadding(dp(10), 0, dp(10), 0)
                    if (index == 0) { setTextColor(teal); setTypeface(null, Typeface.BOLD) }
                    setOnClickListener { select(index) }
                }, -2, -1)
            }
            bar.addView(strip, LayoutParams(0, -1, 1f))
            paged?.scrollTo(0, 0)
            if (candidatesOnly) {
                for (name in listOf("‹", "›", "取消")) {
                    bar.addView(label(16).apply { text = name; setOnClickListener { tap(name) } }, dp(44), -1)
                }
            } else {
                bar.addView(label(23).apply {
                    text = "▾"
                    contentDescription = "展开候选"
                    setOnClickListener { requestCandidates?.invoke(0) }
                }, dp(44), -1)
            }
        } else if (!candidatesOnly) {
            for (n in "1234567890") {
                bar.addView(label(18).apply {
                    text = n.toString()
                    setOnClickListener { tap("=$n") }
                    enableVariants(this, n)
                }, LayoutParams(0, -1, 1f))
            }
        }
    }

    fun closeGrid(): Boolean {
        val grid = expanded ?: return false
        expanded = null
        deck.removeView(grid)
        keys.visibility = VISIBLE
        bar.removeViewAt(0)
        strip.visibility = VISIBLE
        bar.getChildAt(1).visibility = VISIBLE
        resumeCandidates?.invoke()
        return true
    }

    fun appendCandidates(offset: Int, page: Frame, select: (Int) -> Unit) {
        if (offset == 0) {
            if (!composing || expanded != null) return
            val scroll = ScrollView(context)
            scroll.addView(CandidateFlow(context, true), -1, -2)
            expanded = scroll
            // Keep the normal keyboard intact while browsing the same composition.
            keys.visibility = INVISIBLE
            deck.addView(scroll, -1, -1)
            strip.visibility = GONE
            bar.getChildAt(1).visibility = GONE
            bar.addView(row().apply {
                addView(label(17).apply {
                    text = "收起候选  ▴"
                    setTextColor(teal)
                    setOnClickListener { closeGrid() }
                }, LayoutParams(0, -1, 1f))
                addView(label(16).apply {
                    text = "取消"
                    setOnClickListener { tap("取消") }
                }, dp(48), -1)
            }, 0, LayoutParams(0, -1, 1f))
        }
        val scroll = expanded ?: return
        val flow = scroll.getChildAt(0) as CandidateFlow
        if (flow.childCount != offset) return
        page.candidates.forEachIndexed { index, word ->
            flow.addView(label(20).apply {
                text = word
                minimumWidth = dp(50)
                minimumHeight = dp(if (compact) 39 else 48)
                setPadding(dp(12), 0, dp(12), 0)
                ellipsize = android.text.TextUtils.TruncateAt.END
                if (offset + index == 0) setTextColor(teal)
                setOnClickListener { select(offset + index) }
            })
        }
        if (!page.pending || page.candidates.isEmpty()) return
        var requested = false
        fun loadMore() {
            if (!requested && expanded === scroll && flow.height - scroll.scrollY <= scroll.height + dp(90)) {
                requested = true
                requestCandidates?.invoke(flow.childCount)
            }
        }
        scroll.setOnScrollChangeListener { _, _, _, _, _ -> loadMore() }
        scroll.post { loadMore() }
    }

    private fun enableVariants(view: TextView, key: Char) {
        view.setOnLongClickListener {
            val values = Variants.forKey(key)
            if (composing || values.isEmpty()) false
            else {
                showVariants(values)
                true
            }
        }
    }

    private fun showVariants(values: List<String>, offset: Int = 0) {
        variantsVisible = true
        bar.removeAllViews()
        val slots = (bar.width / dp(38) - 1).coerceAtLeast(3)
        val count = if (values.size <= slots) slots else slots - 1
        for (value in values.drop(offset).take(count)) {
            bar.addView(label(21).apply {
                text = value
                setOnClickListener {
                    showFrame(null) {}
                    tap("=$value")
                    if (shifted) { shifted = false; layoutKeys() }
                }
            }, LayoutParams(0, -1, 1f))
        }
        if (values.size > slots) bar.addView(label(22).apply {
            text = "›"
            contentDescription = "更多变体"
            setOnClickListener { showVariants(values, if (offset + count >= values.size) 0 else offset + count) }
        }, dp(40), -1)
        bar.addView(label(20).apply {
            text = "×"
            contentDescription = "关闭变体"
            setOnClickListener { showFrame(null) {} }
        }, dp(40), -1)
    }

    private fun button(name: String, weight: Float, line: LinearLayout) {
        val special = name.length > 1 || name == "中"
        val accent = name == action
        val button = label(if (special) 15 else 21).apply {
            text = name
            contentDescription = when (name) {
                "⇄" -> "切换符号页"
                "⌨" -> "选择键盘"
                "中", "En" -> "切换中英文，长按选择键盘"
                "↵" -> "换行"
                else -> name
            }
            if (accent) setTextColor(Color.WHITE)
            fun shape(color: Int) = GradientDrawable().apply {
                cornerRadius = dp(7).toFloat()
                setColor(color)
            }
            background = StateListDrawable().apply {
                addState(intArrayOf(android.R.attr.state_pressed), shape(Color.rgb(134, 201, 190)))
                addState(intArrayOf(), shape(if (accent) teal else Color.WHITE))
            }
            // Only the panel vibrates, including for long presses and repeats.
            isHapticFeedbackEnabled = false
            if (name == "⇧") {
                shiftKey = this
                updateShiftKey()
                setOnClickListener { press(text.toString()) }
            } else setOnClickListener { press(name) }
            if (name.length == 1 && name[0] !in "中⇧⇄⌨⌫" && !accent) enableVariants(this, name[0])
            if (name == "中" || name == "En") {
                setOnLongClickListener { tap("键盘"); true }
            }
            if (name == "空格" && !direct) enableCursorDrag(this)
            if (name == "⌫") {
                val repeat = object : Runnable {
                    override fun run() {
                        if (isPressed && isAttachedToWindow) {
                            tap("⌫")
                            postDelayed(this, 68)
                        }
                    }
                }
                setOnLongClickListener { repeat.run(); true }
                setOnTouchListener { _, event ->
                    if (event.actionMasked == MotionEvent.ACTION_UP || event.actionMasked == MotionEvent.ACTION_CANCEL) removeCallbacks(repeat)
                    false
                }
            }
        }
        val holder = FrameLayout(context)
        holder.addView(button, FrameLayout.LayoutParams(-1, -1).apply {
            setMargins(dp(2), dp(2), dp(2), dp(2))
        })
        // Keep the gap inside each key's hit target.
        holder.setOnClickListener { button.performClick() }
        line.addView(holder, LayoutParams(0, -1, weight))
    }

    // Let TextView handle ordinary taps and the system long-press timeout.
    private fun enableCursorDrag(space: TextView) {
        var dragging = false
        var anchor = 0f
        val step = dp(12).toFloat()
        space.setOnLongClickListener {
            if (composing || direct) return@setOnLongClickListener false
            dragging = true
            space.text = "←    →"
            true
        }
        space.setOnTouchListener { _, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> anchor = event.x
                MotionEvent.ACTION_MOVE -> if (dragging) {
                    val steps = ((event.x - anchor) / step).toInt()
                    anchor += steps * step
                    repeat(kotlin.math.abs(steps)) { tap(if (steps < 0) "左移" else "右移") }
                } else anchor = event.x
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    dragging = false
                    space.text = "空格"
                }
            }
            false
        }
    }

    fun setEnglish(enabled: Boolean) {
        latin = enabled
        shifted = false
        showFrame(null) {}
        layoutKeys()
    }

    private fun press(name: String) {
        if (variantsVisible) showFrame(null) {}
        when (name) {
            "123", "ABC" -> { symbols = !symbols; alternate = false }
            "⇄" -> alternate = !alternate
            "⇧" -> shifted = !shifted
            "中", "En" -> return tap("切换")
            "⌨" -> return tap("键盘")
            "空格", "⌫", action -> return tap(if (name == action) "回车" else name)
            else -> {
                // The symbol pages are literal. Keep the letter-page punctuation
                // on Core's context-sensitive commit path.
                tap(when {
                    symbols || latin -> "=$name"
                    name == "，" -> ","
                    name == "。" -> "."
                    shifted || name == "," || name == "." -> "=$name"
                    else -> name
                })
                if (!shifted) return
                shifted = false
            }
        }
        layoutKeys()
    }

    private fun layoutKeys() {
        shiftKey = null
        keys.removeAllViews()
        val chinese = !latin && !direct && chinesePunctuation
        val rows = if (symbols) Symbols.rows(chinese, alternate) else Symbols.letters
        val sides = Symbols.spaceKeys(chinese, symbols, alternate)
        val height = dp(if (compact) 39 else 53)
        rows.forEachIndexed { index, letters ->
            val line = row()
            // A ten-symbol middle row can use both half-key margins.
            val inset = index == 1 && letters.length == 9
            if (inset) line.addView(Space(context), LayoutParams(0, -1, 0.5f))
            if (index == 2) button(if (symbols) "⇄" else "⇧", 1f, line)
            for (ch in letters) button(if (shifted && !symbols) ch.uppercase() else ch.toString(), 1f, line)
            if (inset) line.addView(Space(context), LayoutParams(0, -1, 0.5f))
            if (index == 2) button("⌫", 2f, line)
            keys.addView(line, -1, height)
        }
        val bottom = row()
        button(if (symbols) "ABC" else "123", 1f, bottom)
        // Direct input has no language toggle. Keep the picker in its place.
        button(if (direct) "⌨" else if (latin) "En" else "中", 1f, bottom)
        button(sides[0].toString(), 1f, bottom)
        button("空格", 4f, bottom)
        button(sides[1].toString(), 1f, bottom)
        button(action, 2f, bottom)
        keys.addView(bottom, -1, height)
    }
}
