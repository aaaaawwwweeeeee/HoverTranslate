//! 本地语言自动识别（零网络依赖）。
//!
//! 取词层在拿到文本后调用 `detect_language` 一次定案，返回具体语言码，
//! 下游 Provider 不再处理 "auto"。识别策略：
//! 1. Unicode 脚本计数：假名→日文、谚文→韩文、西里尔→俄文、汉字→中文；
//! 2. 非拉丁脚本与拉丁字母混排时，按非空白字符多数判定；
//! 3. 拉丁语系用法语/德语/西/葡/意的高频词表 + 特征字符评分区分；
//! 4. 中文按常见繁体特征字区分 zh-TW / zh-CN。

/// 常见繁体独有字（对应的简体字形不同），出现即视为繁体中文
const TRADITIONAL_MARKS: &[char] = &[
    '們', '這', '來', '學', '國', '說', '時', '後', '體', '點', '門', '開', '關', '長', '東', '車',
    '馬', '鳥', '語', '書', '愛', '漢', '灣', '傳', '還', '進', '動', '經', '業', '廠', '質', '氣',
    '義', '農', '譯', '見', '現', '發', '對', '員', '張', '號', '電', '電', '處', '務', '單', '雙',
];

const EN_WORDS: &[&str] = &[
    "the", "and", "of", "to", "in", "is", "are", "was", "you", "that", "it", "with", "for", "not",
    "this", "have", "from",
];
const FR_WORDS: &[&str] = &[
    "le", "la", "les", "des", "et", "est", "une", "du", "pour", "dans", "avec", "sur", "je", "vous",
    "nous", "il", "elle", "ce", "qui", "pas",
];
const DE_WORDS: &[&str] = &[
    "der", "die", "das", "und", "ist", "nicht", "mit", "sich", "auch", "für", "ein", "eine", "dem",
    "den", "des", "als", "wie", "bei", "noch", "werden",
];
const ES_WORDS: &[&str] = &[
    "el", "los", "las", "que", "está", "son", "una", "para", "como", "pero", "más", "por", "del",
    "al", "se", "su", "sus", "yo", "pero", "cuando",
];
const PT_WORDS: &[&str] = &[
    "os", "as", "não", "você", "dos", "das", "com", "mais", "pelo", "até", "em", "é", "do", "da",
    "no", "na", "numa", "dele", "dela", "muito",
];
const IT_WORDS: &[&str] = &[
    "il", "lo", "gli", "le", "che", "non", "con", "per", "un", "sono", "della", "dei", "nel", "alla",
    "più", "come", "anche", "una", "del", "nel",
];

fn count_words(text: &str, words: &[&str]) -> i32 {
    text.split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .filter(|w| {
            let lower = w.to_lowercase();
            words.iter().any(|cand| *cand == lower)
        })
        .count() as i32
}

fn is_traditional(text: &str) -> bool {
    text.chars().any(|ch| TRADITIONAL_MARKS.contains(&ch))
}

/// 识别文本语言，返回具体语言码。
/// 无法判断时回退 "en"（与历史行为一致）。
pub fn detect_language(text: &str) -> String {
    let mut latin = 0usize;
    let mut cjk = 0usize;
    let mut kana = 0usize;
    let mut hangul = 0usize;
    let mut cyrillic = 0usize;

    for ch in text.chars() {
        if ch.is_whitespace() {
            continue;
        }
        if ('\u{3040}'..='\u{30ff}').contains(&ch) {
            kana += 1;
        } else if ('\u{ac00}'..='\u{d7af}').contains(&ch) {
            hangul += 1;
        } else if ('\u{0400}'..='\u{04ff}').contains(&ch) {
            cyrillic += 1;
        } else if ('\u{4e00}'..='\u{9fff}').contains(&ch) || ('\u{3400}'..='\u{4dbf}').contains(&ch)
        {
            cjk += 1;
        } else if ch.is_alphabetic() {
            latin += 1;
        }
    }

    // 日文：出现假名即可判定（中文文本不含假名）
    if kana > 0 {
        return "ja".to_string();
    }
    if hangul > 0 {
        return "ko".to_string();
    }
    // 混排时以多数脚本为准（如中文句子里的英文单词不影响判定）：
    // CJK 按"字"计数，拉丁文按"词"计数，两者才可比
    let latin_word_count = text
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| {
            !w.is_empty()
                && !w
                    .chars()
                    .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
        })
        .count();
    if cyrillic > 0 && cyrillic >= latin_word_count {
        return "ru".to_string();
    }
    if cjk > 0 && cjk >= latin_word_count {
        return if is_traditional(text) {
            "zh-TW".to_string()
        } else {
            "zh-CN".to_string()
        };
    }
    if latin > 0 {
        return detect_latin(text);
    }
    "en".to_string()
}

/// 拉丁语系细分：特征字符 + 高频词评分
fn detect_latin(text: &str) -> String {
    // 顺序：en, fr, de, es, pt, it
    let mut score = [0i32; 6];

    for ch in text.chars() {
        match ch {
            'ä' | 'ö' | 'ß' => score[2] += 3,
            'ü' => score[2] += 1,
            'ñ' | '¿' | '¡' => score[3] += 4,
            'ã' | 'õ' | 'ª' | 'º' => score[4] += 4,
            'œ' => score[1] += 4,
            'à' | 'è' | 'ù' | 'ê' | 'ë' | 'î' | 'ï' | 'ô' | 'û' | 'â' => score[1] += 2,
            'é' => score[1] += 1,
            'ç' => {
                score[1] += 2;
                score[4] += 2;
            }
            'á' | 'í' | 'ó' | 'ú' => {
                score[3] += 1;
                score[4] += 1;
            }
            _ => {}
        }
    }

    score[0] += count_words(text, EN_WORDS) * 2;
    score[1] += count_words(text, FR_WORDS) * 3;
    score[2] += count_words(text, DE_WORDS) * 3;
    score[3] += count_words(text, ES_WORDS) * 3;
    score[4] += count_words(text, PT_WORDS) * 3;
    score[5] += count_words(text, IT_WORDS) * 3;

    let names = ["en", "fr", "de", "es", "pt", "it"];
    let mut best = 0usize;
    for (i, &s) in score.iter().enumerate() {
        if s > score[best] {
            best = i;
        }
    }
    if score[best] <= 0 {
        return "en".to_string();
    }
    names[best].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn major_scripts() {
        assert_eq!(detect_language("hello world"), "en");
        assert_eq!(detect_language("你好，世界"), "zh-CN");
        assert_eq!(detect_language("這是繁體中文的說明"), "zh-TW");
        assert_eq!(detect_language("こんにちは世界"), "ja");
        assert_eq!(detect_language("안녕하세요"), "ko");
        assert_eq!(detect_language("Привет мир"), "ru");
    }

    #[test]
    fn latin_language_details() {
        assert_eq!(detect_language("The quick brown fox jumps over the lazy dog"), "en");
        assert_eq!(
            detect_language("Le chat est sur le toit et il regarde la lune"),
            "fr"
        );
        assert_eq!(
            detect_language("Der Hund ist nicht in dem Haus und das ist auch gut"),
            "de"
        );
        assert_eq!(
            detect_language("¿Dónde está el baño? Este es un niño pequeño"),
            "es"
        );
        assert_eq!(
            detect_language("Isso não é possível e você não pode fazer mais nada"),
            "pt"
        );
        assert_eq!(
            detect_language("Il gatto non è nella cucina ma è nel giardino"),
            "it"
        );
    }

    #[test]
    fn mixed_script_majority_wins() {
        // 中文为主、夹杂英文单词 → 仍是中文
        assert_eq!(detect_language("这个 interface 的设计有点 problem"), "zh-CN");
        // 英文为主、夹杂汉字 → 仍是英文
        assert_eq!(detect_language("The word for book is 书 in Chinese"), "en");
    }

    #[test]
    fn fallback_is_english() {
        assert_eq!(detect_language("12345 !!!"), "en");
        assert_eq!(detect_language(""), "en");
    }
}
