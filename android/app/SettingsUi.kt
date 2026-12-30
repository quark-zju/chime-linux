package io.github.quarkzju.chime

import android.content.Context
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.view.Gravity
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams
import android.widget.Switch
import android.widget.TextView

internal class SettingsUi(private val ctx: Context) {
    private val dark = ctx.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK ==
        Configuration.UI_MODE_NIGHT_YES
    private fun color(day: String, night: String) = Color.parseColor(if (dark) night else day)
    val surface = color("#FFFFFF", "#1A2422")
    val ink = color("#142F2D", "#ECF5F1")
    val quiet = color("#506764", "#B1C6C0")
    val teal = color("#006C61", "#81D8C8")
    val tint = color("#CBF2E9", "#194D46")
    val line = color("#E7EFED", "#293633")

    fun dp(n: Int) = (n * ctx.resources.displayMetrics.density + .5f).toInt()
    fun column() = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    fun row() = LinearLayout(ctx).apply { gravity = Gravity.CENTER_VERTICAL }
    fun text(value: String, size: Int = 16, color: Int = ink, bold: Boolean = false) =
        TextView(ctx).apply {
            text = value
            textSize = size.toFloat()
            setTextColor(color)
            if (bold) typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        }

    fun shape(fill: Int, radius: Int = 18) = GradientDrawable().apply {
        setColor(fill)
        cornerRadius = dp(radius).toFloat()
    }

    fun icon(name: String, color: Int = teal) = ImageView(ctx).apply {
        val id = resources.getIdentifier("ic_$name", "drawable", ctx.packageName)
        setImageResource(id)
        setColorFilter(color)
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    fun View.press(action: () -> Unit) {
        background = RippleDrawable(ColorStateList.valueOf(0x24008779), null, shape(Color.WHITE, 14))
        isFocusable = true
        setOnClickListener { action() }
    }

    fun LinearLayout.section(title: String, build: LinearLayout.() -> Unit) {
        addView(text(title, 14, teal, true).apply { setPadding(dp(6), dp(18), 0, dp(7)) })
        addView(column().apply {
            background = shape(surface)
            clipToOutline = true
            build()
        })
    }

    fun LinearLayout.item(title: String, glyph: String? = null, detail: String = "",
                          value: String = "", end: String? = "chevron",
                          custom: View? = null, click: (() -> Unit)? = null) {
        if (childCount > 0) addView(View(ctx).apply { setBackgroundColor(line) },
            LayoutParams(-1, dp(1)).apply { marginStart = dp(if (glyph == null) 16 else 52) })
        val entry = row().apply {
            minimumHeight = dp(56)
            setPadding(dp(16), dp(10), dp(14), dp(10))
            if (glyph != null) addView(icon(glyph), LayoutParams(dp(22), dp(22)).apply { marginEnd = dp(14) })
            addView(column().apply {
                addView(text(title))
                if (detail.isNotEmpty()) addView(text(detail, 13, quiet).apply { setPadding(0, dp(3), dp(8), 0) })
            }, LayoutParams(0, -2, 1f))
            if (value.isNotEmpty()) addView(text(value, 14, teal))
            if (custom != null) addView(custom)
            else if (click != null && end != null) addView(icon(end, if (end == "check") teal else quiet),
                LayoutParams(dp(18), dp(18)).apply { marginStart = dp(5) })
            if (click != null) press(click)
        }
        addView(entry)
    }

    fun LinearLayout.toggle(title: String, enabled: Boolean, glyph: String? = null,
                            detail: String = "", change: (Boolean) -> Unit) {
        val control = Switch(ctx).apply {
            isChecked = enabled
            contentDescription = title
            isFocusable = false
            isClickable = false
            setOnCheckedChangeListener { _, checked -> change(checked) }
        }
        item(title, glyph, detail, custom = control) { control.toggle() }
    }
}
