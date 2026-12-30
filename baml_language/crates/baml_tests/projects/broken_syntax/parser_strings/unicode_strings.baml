// Test Unicode and special character handling
class UnicodeStrings {
  // Emoji support
  @alias("🎉")
  emoji_basic: string
  @alias("🎉🎊🎈")
  emoji_multiple: string
  @description("Hello 👋 World 🌍")
  emoji_in_text: string
  
  // Different languages
  @alias("你好世界")
  chinese: string
  @alias("مرحبا بالعالم")
  arabic: string
  @alias("こんにちは世界")
  japanese: string
  @alias("Привет мир")
  russian: string
  
  // Special characters
  @description("α + β = γ")
  math_symbols: string
  @alias("Price: €100 or $120 or ¥1000")
  currency: string
  @description("→ ← ↑ ↓ ⇒ ⇐")
  arrows: string
  
  // Zero-width and special Unicode
  @alias("Hello​World")
  zero_width: string // Contains zero-width space
  @alias("‏Hello World‏")
  rtl_override: string // RTL override characters
}

// Test Unicode in function names and prompts
function 处理文本(输入: string) -> string {
  `
    Process the text: ${输入}
    Return result with emojis: ✅ or ❌
  `
}
