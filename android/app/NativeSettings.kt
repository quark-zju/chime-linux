package io.github.quarkzju.chime

import android.content.Context
import android.os.Handler
import android.os.Looper
import org.json.JSONObject
import java.io.File

// All disk operations run on the settings executor or the keyboard worker.
// The IME and activity share one process. Cache only the values needed to draw keys.
internal object NativeSettings {
    external fun request(root: ByteArray, operation: Int, payload: ByteArray): ByteArray?

    @Volatile var scheme = Scheme.MICROSOFT
        private set
    @Volatile var chinesePunctuation = true
        private set
    var onChanged: (() -> Unit)? = null // main thread only

    private fun call(context: Context, op: Int, data: ByteArray = byteArrayOf()): ByteArray {
        System.loadLibrary("chime")
        val dir = File(context.filesDir, "keyboard")
        return checkNotNull(request(dir.path.toByteArray(), op, data)) { "无法读取或保存输入法数据" }
    }

    @Synchronized fun read(context: Context): JSONObject {
        val prefs = context.getSharedPreferences("keyboard", Context.MODE_PRIVATE)
        val legacy = prefs.getString("scheme", null)
        if (legacy != null || !File(context.filesDir, "keyboard/profile/config.toml").exists()) {
            val old = Scheme.values().firstOrNull { it.name == legacy } ?: Scheme.MICROSOFT
            val config = patch(context, JSONObject().put("scheme", old.name.lowercase()))
            if (legacy != null) prefs.edit().remove("scheme").commit()
            return config
        }
        return decode(call(context, 0))
    }

    private fun decode(bytes: ByteArray): JSONObject {
        val config = JSONObject(bytes.decodeToString())
        scheme = Scheme.valueOf(config.getString("scheme").uppercase())
        chinesePunctuation = config.getBoolean("chinese_punctuation")
        return config
    }

    private fun notifyKeyboard() {
        Handler(Looper.getMainLooper()).post { onChanged?.invoke() }
    }

    @Synchronized fun patch(context: Context, values: JSONObject): JSONObject {
        val config = decode(call(context, 1, values.toString().toByteArray()))
        notifyKeyboard()
        return config
    }

    fun export(context: Context) = call(context, 2)

    fun merge(context: Context, bytes: ByteArray): JSONObject {
        val report = JSONObject(call(context, 3, bytes).decodeToString())
        notifyKeyboard()
        return report
    }

    fun reload(context: Context) { call(context, 4) }
}
