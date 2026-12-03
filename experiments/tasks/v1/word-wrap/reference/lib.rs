/// Greedily wraps `text` into lines of at most `width` characters.
///
/// Words are maximal runs of non-whitespace; they are joined by single spaces. A word
/// longer than `width` sits alone on its own line. Text with no words gives no lines.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut line_len = 0usize;
    for word in text.split_whitespace() {
        let wlen = word.chars().count();
        if line_len > 0 && line_len + 1 + wlen > width {
            lines.push(std::mem::take(&mut line));
            line_len = 0;
        }
        if line_len > 0 {
            line.push(' ');
            line_len += 1;
        }
        line.push_str(word);
        line_len += wlen;
    }
    if line_len > 0 {
        lines.push(line);
    }
    lines
}
