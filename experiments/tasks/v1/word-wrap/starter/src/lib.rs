/// Greedily wraps `text` into lines of at most `width` characters.
///
/// Words are maximal runs of non-whitespace; they are joined by single spaces. A word
/// longer than `width` sits alone on its own line. Text with no words gives no lines.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let _ = (text, width);
    todo!()
}
