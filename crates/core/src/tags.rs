/// Normalize a user-typed tag: trim, drop a leading '#', lowercase, collapse whitespace.
/// Returns None for empty results.
pub fn normalize(raw: &str) -> Option<String> {
    let s = raw.trim().trim_start_matches('#').trim();
    let s: String = s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let s: String = s.chars().take(64).collect();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn normalizes() {
        assert_eq!(normalize("  #Funny   Cat "), Some("funny cat".into()));
        assert_eq!(normalize(" # "), None);
    }
}
