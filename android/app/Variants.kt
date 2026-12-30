package io.github.quarkzju.chime

// Group math alphabets by style, including Unicode's non-contiguous letterlike
// symbols. Index by code point so supplementary characters stay intact.
internal object Variants {
    private val alphabet = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"
    private val styles = listOf(
        "𝑎𝑏𝑐𝑑𝑒𝑓𝑔ℎ𝑖𝑗𝑘𝑙𝑚𝑛𝑜𝑝𝑞𝑟𝑠𝑡𝑢𝑣𝑤𝑥𝑦𝑧𝐴𝐵𝐶𝐷𝐸𝐹𝐺𝐻𝐼𝐽𝐾𝐿𝑀𝑁𝑂𝑃𝑄𝑅𝑆𝑇𝑈𝑉𝑊𝑋𝑌𝑍",
        "𝐚𝐛𝐜𝐝𝐞𝐟𝐠𝐡𝐢𝐣𝐤𝐥𝐦𝐧𝐨𝐩𝐪𝐫𝐬𝐭𝐮𝐯𝐰𝐱𝐲𝐳𝐀𝐁𝐂𝐃𝐄𝐅𝐆𝐇𝐈𝐉𝐊𝐋𝐌𝐍𝐎𝐏𝐐𝐑𝐒𝐓𝐔𝐕𝐖𝐗𝐘𝐙",
        "𝕒𝕓𝕔𝕕𝕖𝕗𝕘𝕙𝕚𝕛𝕜𝕝𝕞𝕟𝕠𝕡𝕢𝕣𝕤𝕥𝕦𝕧𝕨𝕩𝕪𝕫𝔸𝔹ℂ𝔻𝔼𝔽𝔾ℍ𝕀𝕁𝕂𝕃𝕄ℕ𝕆ℙℚℝ𝕊𝕋𝕌𝕍𝕎𝕏𝕐ℤ",
        "𝒶𝒷𝒸𝒹ℯ𝒻ℊ𝒽𝒾𝒿𝓀ℓ𝓂𝓃ℴ𝓅𝓆𝓇𝓈𝓉𝓊𝓋𝓌𝓍𝓎𝓏𝒜ℬ𝒞𝒟ℰℱ𝒢ℋℐ𝒥𝒦ℒℳ𝒩𝒪𝒫𝒬ℛ𝒮𝒯𝒰𝒱𝒲𝒳𝒴𝒵",
    ).map { it.codePoints().toArray() }

    private val punctuation = listOf(
        "\"“”„" to "“”\"„«»＂",
        "'‘’" to "’‘'‚′＇",
        "<《" to "<＜≤≪‹«〈《",
        ">》" to ">＞≥≫›»〉》",
        "=" to "=＝≠≈≤≥≡",
        "-—" to "-–—−－‑",
        "+" to "+＋±∓⁺",
        "@" to "@＠﹫",
        "&" to "&＆﹠⅋",
        "§" to "§¶※",
        "*" to "*＊∗✱⋆",
        "%" to "%％‰‱℅",
        "/" to "/／⁄∕÷\\",
        "\\" to "\\＼∖/",
        "|" to "|｜∣∥‖¦",
        "~" to "~～∼≈〜",
        "^" to "^＾ˆ∧",
        "`" to "`｀ˋ′",
        "!" to "!！¡",
        "?" to "?？¿",
        ":" to ":：∶",
        ";" to ";；﹔",
        "," to ",，﹐",
        "、" to "、，,",
        ".。…" to ".。．…",
        "#" to "#＃♯",
        "•" to "•·∙‣◦●",
        "×" to "×·⋅✕✖",
        "÷" to "÷/∕⁄",
        "√" to "√∛∜",
        "°" to "°º˚℃℉",
        "(" to "(（⁽₍",
        ")" to ")）⁾₎",
        "[【" to "[［【〔〖",
        "]】" to "]］】〕〗",
        "{" to "{｛﹛",
        "}" to "}｝﹜",
        "「" to "「『｢",
        "」" to "」』｣",
        "✓" to "✓✔☑",
        "π" to "πΠϖ𝜋𝝅",
        "∆" to "∆Δδ△",
        "£" to "£￡₤€\$¥¢",
        "¢" to "¢￠\$€£¥",
        "€" to "€\$£¥¢",
        "¥" to "¥￥\$€£¢",
        "\$" to "\$＄€£¥¢",
        "©" to "©ⓒ℗®™",
        "®" to "®ⓡ©™℠",
        "™" to "™℠©®",
        "_" to "_＿—–﹏",
    )

    fun forKey(key: Char): List<String> {
        val index = alphabet.indexOf(key)
        if (index >= 0) {
            val other = alphabet[(index + 26) % 52]
            return buildList {
                add(other.toString())
                add((key + 0xfee0).toString())
                add((other + 0xfee0).toString())
                when (key) {
                    'd' -> add("∂")
                    'e' -> add("ℇ")
                    'h' -> add("ℏ")
                    'p' -> add("℘")
                }
                for (style in styles) add(String(Character.toChars(style[index])))
            }
        }
        if (key in '0'..'9') {
            val n = key - '0'
            return listOf(key + 0xfee0, "⁰¹²³⁴⁵⁶⁷⁸⁹"[n], "₀₁₂₃₄₅₆₇₈₉"[n], "⓪①②③④⑤⑥⑦⑧⑨"[n])
                .map { it.toString() }
        }
        val ascii = if (key in '！'..'～') key - 0xfee0 else key
        val group = punctuation.firstOrNull { ascii in it.first }?.second ?: return emptyList()
        return group.codePoints().toArray().filter { it != key.code }.map { String(Character.toChars(it)) }
    }
}
