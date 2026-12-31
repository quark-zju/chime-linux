package io.github.quarkzju.chime

import android.view.KeyEvent

// Keep key policy independent of the editor and the asynchronous decoder.
internal class HardwareKeys {
    private var shift: Pair<Int, Int>? = null

    fun reset() { shift = null }

    fun down(device: Int, key: Int, unicode: Int, modified: Boolean, repeat: Int,
             latin: Boolean, editing: Boolean): String? {
        val alone = shift == null
        shift = null
        if (modified) return null
        if (key == KeyEvent.KEYCODE_SHIFT_LEFT || key == KeyEvent.KEYCODE_SHIFT_RIGHT) {
            if (alone && repeat == 0) shift = device to key
            return null
        }
        if (latin) return null
        return when (key) {
            KeyEvent.KEYCODE_DEL -> if (editing) "⌫" else null
            KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> if (editing) "回车" else null
            KeyEvent.KEYCODE_SPACE -> if (editing) "空格" else null
            KeyEvent.KEYCODE_ESCAPE -> if (editing) "取消" else null
            KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_PAGE_UP -> if (editing) "‹" else null
            KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.KEYCODE_DPAD_DOWN, KeyEvent.KEYCODE_PAGE_DOWN -> if (editing) "›" else null
            else -> when (unicode) {
                in 'a'.code..'z'.code -> unicode.toChar().toString()
                in 'A'.code..'Z'.code -> "=${unicode.toChar()}"
                in '0'.code..'9'.code -> if (editing) unicode.toChar().toString() else null
                '='.code -> "==" // The first = marks a literal in the panel protocol.
                in 33..126 -> unicode.toChar().toString()
                else -> null
            }
        }
    }

    fun up(device: Int, key: Int, canceled: Boolean): Boolean {
        val toggle = !canceled && shift == (device to key)
        shift = null
        return toggle
    }
}
