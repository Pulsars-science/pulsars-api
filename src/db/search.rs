//! The text search of the public lists: courses, exercises, exams,
//! resources and news.
//!
//! A search is a list of words. Each must be found in the text, in any
//! order, whatever the case, the accents, the spaces and the punctuation:
//! `alex net`, `Alexnet` and `ALEX-NET` all find « AlexNet », `algebre`
//! finds « Algèbre ». Both sides are reduced to the same key: the text in
//! SQL by `search_key!`, the words here by [`patterns`].

/// Accented letters and the letter each is searched as. The same two lists
/// are in `search_key!` (a test compares them).
pub(crate) const ACCENTS: &str = "àáâãäåçèéêëìíîïñòóôõöùúûüýÿÀÁÂÃÄÅÇÈÉÊËÌÍÎÏÑÒÓÔÕÖÙÚÛÜÝ";
pub(crate) const PLAIN: &str = "aaaaaaceeeeiiiinooooouuuuyyaaaaaaceeeeiiiinooooouuuuy";

/// Punctuation outside ASCII that the key drops too.
pub(crate) const PUNCTUATION: &str = "’«»…–—";

/// The `LIKE` patterns of the search `q`, one per word: a text matches when
/// its key matches them all (`LIKE ALL`). A search without a letter or a
/// digit matches nothing.
pub fn patterns(q: &str) -> Vec<String> {
    let words: Vec<String> = q
        .split_whitespace()
        .map(key)
        .filter(|word| !word.is_empty())
        .map(|word| format!("%{word}%"))
        .collect();
    if words.is_empty() {
        // No key is empty: this pattern matches no row.
        return vec![String::new()];
    }
    words
}

/// `word` as `search_key!` writes it. What is left holds no `LIKE`
/// metacharacter: `%`, `_` and `\` are punctuation.
fn key(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    for c in word.chars() {
        if c.is_whitespace() || c.is_ascii_punctuation() || PUNCTUATION.contains(c) {
            continue;
        }
        match ACCENTS.chars().position(|accent| accent == c) {
            Some(at) => out.extend(PLAIN.chars().nth(at)),
            None => out.extend(c.to_lowercase()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_pattern_per_word_without_case_accents_or_punctuation() {
        assert_eq!(patterns("Alex  NET"), vec!["%alex%", "%net%"]);
        assert_eq!(patterns("Algèbre"), vec!["%algebre%"]);
        assert_eq!(patterns("ÉTÉ l’été"), vec!["%ete%", "%lete%"]);
        assert_eq!(patterns("26-MATJ1ME1"), vec!["%26matj1me1%"]);
        assert_eq!(patterns("50%_a\\b ?"), vec!["%50ab%"]);
        assert_eq!(patterns("Физика 卷积"), vec!["%физика%", "%卷积%"]);
    }

    #[test]
    fn nothing_to_search_matches_nothing() {
        assert_eq!(patterns("%% __"), vec![""]);
    }

    #[test]
    fn the_sql_key_uses_the_same_letters() {
        assert_eq!(ACCENTS.chars().count(), PLAIN.chars().count());
        let sql = search_key!("x");
        assert!(sql.contains(&format!("'{ACCENTS}', '{PLAIN}'")));
        assert!(sql.contains(PUNCTUATION));
    }
}
