//! The options of a provider's sign-in choice (`Select` prompt): which one
//! the provider marks as its default.

/// Index of the option the provider marks as its default: the first label
/// with a parenthesized `default` qualifier, as in `Browser login (default)`
/// or `Device code (recommended, default)`. Case doesn't matter; `default`
/// elsewhere in a label (`Use the default browser`) does not count.
pub fn default_option<'a>(labels: impl IntoIterator<Item = &'a str>) -> Option<usize> {
    labels.into_iter().position(marks_default)
}

fn marks_default(label: &str) -> bool {
    label.split('(').skip(1).any(|group| {
        group.split_once(')').is_some_and(|(inside, _)| {
            inside
                .split(',')
                .any(|word| word.trim().eq_ignore_ascii_case("default"))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_qualified_default() {
        let labels = ["Copy code login (headless)", "Browser login (default)"];
        assert_eq!(default_option(labels), Some(1));
    }

    #[test]
    fn qualifier_may_share_parentheses_and_case() {
        assert_eq!(
            default_option(["API key", "Device code (Recommended, DEFAULT)"]),
            Some(1)
        );
    }

    #[test]
    fn the_word_outside_a_qualifier_is_not_a_default() {
        let labels = [
            "Use the default browser",
            "Paste a key (defaults to env)",
            "Login (default",
        ];
        assert_eq!(default_option(labels), None);
    }

    #[test]
    fn the_first_marked_option_wins() {
        assert_eq!(default_option(["A", "B (default)", "C (default)"]), Some(1));
    }
}
