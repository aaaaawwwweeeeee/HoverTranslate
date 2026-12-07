//! 目标词命中算法与文本清理。
//!
//! 规则（设计文档 §11.3）：
//! 1. 鼠标点位于某词框内 → 选该词；
//! 2. 否则取距离最近的词；
//! 3. 优先同一行的词；
//! 4. 距离超过阈值 → 判定未命中；
//! 5. 词框重叠时取面积更小、距离更近者。

use crate::model::ScreenRect;

#[derive(Debug, Clone)]
pub struct WordBox {
    pub text: String,
    pub rect: ScreenRect,
    pub line_index: usize,
}

/// 英文单词清理：去除首尾标点，保留内部撇号与连字符
pub fn clean_word(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 64 {
        return None;
    }
    // 只处理单行文本
    if trimmed.contains('\n') || trimmed.contains('\r') {
        let first = trimmed.lines().next().unwrap_or("").trim();
        if first.is_empty() {
            return None;
        }
        return clean_word(first);
    }

    let is_trim_char = |c: char| -> bool {
        matches!(
            c,
            '.' | ','
                | ';'
                | ':'
                | '!'
                | '?'
                | '"'
                | '\''
                | '“'
                | '”'
                | '‘'
                | '’'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '<'
                | '>'
                | '«'
                | '»'
                | '|'
                | '/'
                | '\\'
                | '`'
                | '~'
                | '*'
                | '_'
                | '+'
                | '='
                | '#'
                | '@'
                | '$'
                | '%'
                | '^'
                | '&'
                | '…'
                | '·'
                | '•'
                | '。'
                | '，'
                | '、'
                | '；'
                | '：'
                | '！'
                | '？'
                | '（'
                | '）'
                | '【'
                | '】'
                | '《'
                | '》'
        )
    };

    let mut start = 0usize;
    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    // 注意：这里必须用「字符数」而不是字节数。
    // chars 是按字符建的索引表，若用 trimmed.len()（字节数）作为 end，
    // 遇到中文、弯引号等多字节字符时就会越界 panic。
    let mut end = chars.len();

    while start < chars.len() && is_trim_char(chars[start].1) {
        start += 1;
    }
    while end > start && is_trim_char(chars[end - 1].1) {
        end -= 1;
    }
    if start >= end {
        return None;
    }
    let slice_start = chars[start].0;
    let slice_end = chars[end - 1].0 + chars[end - 1].1.len_utf8();
    let core = &trimmed[slice_start..slice_end];

    if core.is_empty() || core.chars().count() > 48 {
        return None;
    }
    if core.chars().any(|c| c.is_whitespace()) {
        return None;
    }

    let total = core.chars().count();
    let mut letters = 0usize;
    for ch in core.chars() {
        if ch.is_alphanumeric() || ('\u{4e00}'..='\u{9fff}').contains(&ch) {
            letters += 1;
        }
    }
    if letters == 0 {
        return None;
    }
    // 异常字符比例过高（OCR 噪声）直接放弃
    if letters * 100 / total < 60 {
        return None;
    }
    // 纯数字不算词
    if core.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }

    Some(core.to_string())
}

/// 从 OCR 结果中挑选目标词
pub fn select_ocr_word(
    words: &[WordBox],
    x: i32,
    y: i32,
    line_texts: &[String],
) -> Option<(String, String, ScreenRect)> {
    if words.is_empty() {
        return None;
    }

    let heights: Vec<i32> = words.iter().map(|w| w.rect.height()).filter(|h| *h > 0).collect();
    let median_height = if heights.is_empty() {
        16
    } else {
        let mut sorted = heights.clone();
        sorted.sort_unstable();
        sorted[sorted.len() / 2].max(8)
    };

    // 1. 命中测试：取面积最小的包含框
    let mut hit: Option<&WordBox> = None;
    for w in words {
        let padded = ScreenRect::new(
            w.rect.left - 2,
            w.rect.top - 2,
            w.rect.right + 2,
            w.rect.bottom + 2,
        );
        if padded.contains(x, y) {
            match hit {
                None => hit = Some(w),
                Some(prev) => {
                    let prev_area = prev.rect.width() * prev.rect.height();
                    let cur_area = w.rect.width() * w.rect.height();
                    if cur_area < prev_area {
                        hit = Some(w);
                    }
                }
            }
        }
    }

    let chosen = match hit {
        Some(w) => w,
        None => {
            // 2/3. 距离最近，优先同一行
            let mut best: Option<(&WordBox, f64, bool)> = None;
            for w in words {
                let dist = w.rect.distance_to(x, y);
                let same_row = y >= w.rect.top - median_height / 2
                    && y <= w.rect.bottom + median_height / 2;
                let score = if same_row { dist } else { dist + median_height as f64 * 0.75 };
                match best {
                    None => best = Some((w, score, same_row)),
                    Some((_, best_score, _)) => {
                        if score < best_score {
                            best = Some((w, score, same_row));
                        }
                    }
                }
            }
            let (w, score, _) = best?;
            // 4. 距离阈值：约一个字高的 1.8 倍
            let threshold = (median_height as f64 * 1.8).max(18.0);
            if score > threshold {
                return None;
            }
            w
        }
    };

    let line_text = line_texts
        .get(chosen.line_index)
        .cloned()
        .unwrap_or_else(|| chosen.text.clone());

    Some((chosen.text.clone(), line_text, chosen.rect))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_strips_punctuation() {
        assert_eq!(clean_word("\"Hello,\"").unwrap(), "Hello");
        assert_eq!(clean_word("(world)").unwrap(), "world");
        assert_eq!(clean_word("don't").unwrap(), "don't");
        assert_eq!(clean_word("well-known").unwrap(), "well-known");
        assert!(clean_word("...").is_none());
    }

    #[test]
    fn clean_rejects_sentences() {
        assert!(clean_word("hello world").is_none());
        assert!(clean_word("12345").is_none());
        assert!(clean_word("   ").is_none());
    }

    #[test]
    fn clean_handles_multibyte_text() {
        // 回归测试：多字节字符曾导致索引越界 panic
        assert_eq!(clean_word("“hello”").unwrap(), "hello");
        assert_eq!(clean_word("hello。").unwrap(), "hello");
        assert_eq!(clean_word("(你好)").unwrap(), "你好");
        assert_eq!(clean_word("“world”").unwrap(), "world");
        assert!(clean_word("“”").is_none());
        assert!(clean_word("，").is_none());
    }

    #[test]
    fn hit_test_prefers_containing_word() {
        let words = vec![
            WordBox {
                text: "hello".into(),
                rect: ScreenRect::new(100, 100, 160, 120),
                line_index: 0,
            },
            WordBox {
                text: "world".into(),
                rect: ScreenRect::new(170, 100, 230, 120),
                line_index: 0,
            },
        ];
        let lines = vec!["hello world".to_string()];
        let picked = select_ocr_word(&words, 180, 110, &lines).unwrap();
        assert_eq!(picked.0, "world");
        assert_eq!(picked.1, "hello world");
    }

    #[test]
    fn nearest_word_within_threshold() {
        let words = vec![WordBox {
            text: "hello".into(),
            rect: ScreenRect::new(100, 100, 160, 120),
            line_index: 0,
        }];
        let lines = vec!["hello".to_string()];
        assert!(select_ocr_word(&words, 162, 110, &lines).is_some());
        assert!(select_ocr_word(&words, 400, 400, &lines).is_none());
    }
}
