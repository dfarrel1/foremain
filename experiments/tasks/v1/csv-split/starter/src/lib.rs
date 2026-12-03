/// Splits one CSV line into fields using RFC 4180 quoting.
///
/// Quoted fields may contain commas and doubled quotes (`""` for one `"`). Returns
/// `None` if the line does not follow the quoting rules.
pub fn split_csv_line(line: &str) -> Option<Vec<String>> {
    let _ = line;
    todo!()
}
