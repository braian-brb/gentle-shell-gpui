//! Where a Select dialog sits in a pending `ask_user_question`
//! questionnaire. Over RPC, Gentle Shell asks each question as its own
//! `select` titled `"<header>: <question>"`; the desktop feed publishes the
//! whole questionnaire, so the title gives the dialog's position in it.

/// The position of a dialog in a questionnaire: `index` is 0-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub index: usize,
    pub total: usize,
}

/// The step whose `"<header>: <question>"` is `title`, among the
/// questionnaire's `(header, question)` pairs in order. `None` for a
/// single question (it looks as it always did), for a title that matches
/// none (another dialog, an older Gentle Shell, a feed not arrived yet) and
/// for one that matches several (the position can't be told).
///
/// The feed strips control characters and cuts long questions with `…`, so
/// the title is compared the same way.
pub fn step<'a>(
    title: &str,
    questions: impl ExactSizeIterator<Item = (Option<&'a str>, &'a str)>,
) -> Option<Step> {
    let total = questions.len();
    if total < 2 {
        return None;
    }
    let title: String = title.chars().filter(|c| !feed_strips(*c)).collect();
    let mut found = None;
    for (index, (header, question)) in questions.enumerate() {
        let Some(asked) = title
            .strip_prefix(header.unwrap_or_default())
            .and_then(|rest| rest.strip_prefix(": "))
        else {
            continue;
        };
        let matches = asked == question
            || question
                .strip_suffix('…')
                .is_some_and(|cut| !cut.is_empty() && asked.starts_with(cut));
        if matches {
            if found.is_some() {
                return None;
            }
            found = Some(Step { index, total });
        }
    }
    found
}

/// The control characters the desktop feed removes from its text.
fn feed_strips(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}' | '\u{9b}')
}

#[cfg(test)]
mod tests {
    use super::{Step, step};

    fn at(title: &str, questions: &[(Option<&str>, &str)]) -> Option<Step> {
        step(title, questions.iter().copied())
    }

    const THREE: [(Option<&str>, &str); 3] = [
        (Some("Language"), "Which language?"),
        (Some("Database"), "Which database?"),
        (Some("Deploy"), "Where do we deploy?"),
    ];

    #[test]
    fn a_dialog_finds_its_question() {
        assert_eq!(
            at("Database: Which database?", &THREE),
            Some(Step { index: 1, total: 3 })
        );
        assert_eq!(
            at("Deploy: Where do we deploy?", &THREE),
            Some(Step { index: 2, total: 3 })
        );
    }

    #[test]
    fn other_dialogs_have_no_step() {
        assert_eq!(at("Pick a model", &THREE), None);
        // Same question under another header: not this questionnaire's.
        assert_eq!(at("Storage: Which database?", &THREE), None);
        assert_eq!(at("Database: Which database? (current: x)", &THREE), None);
    }

    #[test]
    fn a_single_question_has_no_step() {
        assert_eq!(at("Language: Which language?", &THREE[..1]), None);
    }

    #[test]
    fn duplicate_titles_have_no_step() {
        let twice = [THREE[0], THREE[1], THREE[0]];
        assert_eq!(at("Language: Which language?", &twice), None);
        assert_eq!(
            at("Database: Which database?", &twice),
            Some(Step { index: 1, total: 3 })
        );
    }

    #[test]
    fn titles_match_the_feed_s_cut_and_cleaned_text() {
        let long = "Which of these very long options".to_string() + &"x".repeat(40);
        let questions = [(Some("Long"), "Which of these very…"), THREE[1]];
        assert_eq!(
            at(&format!("Long: {long}"), &questions),
            Some(Step { index: 0, total: 2 })
        );
        let questions = [(Some("Plan"), "Ready?"), THREE[1]];
        assert_eq!(
            at("Plan: Rea\rdy?", &questions),
            Some(Step { index: 0, total: 2 })
        );
        // A missing header in the feed is an empty one in the title.
        let questions = [(None, "Ready?"), THREE[1]];
        assert_eq!(
            at(": Ready?", &questions),
            Some(Step { index: 0, total: 2 })
        );
    }
}
