//! Joins recogniser sentencepiece tokens into timed words (`AsrTokens.kt`).

pub struct AsrTokens;

impl AsrTokens {
    pub fn merge(tokens: &[String], timestamps: &[f64]) -> Vec<(f64, String)> {
        let mut words = Vec::new();
        let mut current = String::new();
        let mut start = 0.0;
        for (index, token) in tokens.iter().enumerate() {
            let starts_word = token.starts_with('▁') || token.starts_with(' ') || current.is_empty();
            if starts_word {
                if !current.is_empty() {
                    words.push((start, std::mem::take(&mut current)));
                }
                current.clear();
                start = timestamps.get(index).copied().unwrap_or(0.0);
            }
            current.push_str(token.trim_start_matches(['▁', ' ']));
        }
        if !current.is_empty() {
            words.push((start, current));
        }
        words
    }
}

#[cfg(test)]
mod tests {
    use super::AsrTokens;

    #[test]
    fn tokens_merge_into_timed_words() {
        let tokens: Vec<String> = ["▁he", "llo", "▁wor", "ld"]
            .into_iter()
            .map(str::to_string)
            .collect();
        let words = AsrTokens::merge(&tokens, &[0.1, 0.2, 0.5, 0.6]);
        assert_eq!(
            words,
            vec![(0.1, "hello".to_string()), (0.5, "world".to_string())]
        );
    }
}
