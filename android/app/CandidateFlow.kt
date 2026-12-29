package io.github.quarkzju.chime

import android.content.Context
import android.view.View
import android.view.ViewGroup

// Keep complete candidates on a line. Only a word wider than the entire
// viewport is ellipsized. The expanded list uses the same widths and wraps.
internal class CandidateFlow(context: Context, private val wrap: Boolean) : ViewGroup(context) {
    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val width = MeasureSpec.getSize(widthMeasureSpec)
        val limit = MeasureSpec.makeMeasureSpec(width, MeasureSpec.AT_MOST)
        val height = if (wrap) MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED) else heightMeasureSpec
        for (i in 0 until childCount) getChildAt(i).measure(limit, height)
        setMeasuredDimension(width, resolveSize(place(width, false), heightMeasureSpec))
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        place(r - l, true)
    }

    private fun place(width: Int, layout: Boolean): Int {
        var x = 0
        var y = 0
        var line = 0
        for (i in 0 until childCount) {
            val child = getChildAt(i)
            val w = child.measuredWidth
            if (x + w > width && wrap) {
                y += line
                line = 0
                x = 0
            }
            if (layout) {
                child.visibility = if (x + w <= width) View.VISIBLE else View.INVISIBLE
                child.layout(x, y, x + w, y + child.measuredHeight)
            }
            x += w
            line = maxOf(line, child.measuredHeight)
        }
        return y + line
    }
}
