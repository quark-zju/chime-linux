package io.github.quarkzju.chime

internal object Symbols {
    val letters = listOf("qwertyuiop", "asdfghjkl", "zxcvbnm")

    fun rows(chinese: Boolean, alternate: Boolean) = when {
        chinese && alternate -> listOf("~`|•√π÷×*§", "£¢€¥^°=「」\\", "%‘’™✓［］")
        chinese -> listOf("@#\$_&-+（）／", "，。*%=…—【】", "、“”：；！？")
        alternate -> listOf("~`|•√π÷×§∆", "£¢€¥^°={}\\", "%©®™✓[]")
        else -> listOf("@#\$_&-+()/", ",.%=[]{}|", "*\"':;!?")
    }

    fun spaceKeys(chinese: Boolean, symbols: Boolean, alternate: Boolean) = when {
        symbols -> if (chinese && alternate) "《》" else "<>"
        chinese -> "，。"
        else -> ",."
    }
}
