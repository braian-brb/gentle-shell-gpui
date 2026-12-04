//! zanagsu: Claude Code's `AskUserQuestion`, as dialogs the app answers.
//!
//! The tool's input is a list of questions (`header`, `question`, `options`
//! with `label` and `description`, `multiSelect`). The app only has Pi's
//! dialogs (`select`, `input`), so [`Asking`] walks the questions one dialog
//! at a time: a `select` per question (the options, then `Other…`), a
//! multi-select as checkbox rows the app draws as such (`[x] …`, `[ ] …`)
//! plus a `Done` action, re-shown after every toggle, and an `input` for the
//! free text of `Other…`. Its end is one [`Answer`] per question.
//!
//! Those answers go back two ways: to a Claude Code launched with
//! `--permission-prompt-tool stdio` as the tool's `updatedInput` with
//! `answers` (question → chosen labels, joined with `, `: what the Agent SDK
//! does), and to a Claude Code running in a pane as the keys its own dialog
//! takes ([`keys`]).

use serde_json::{Map, Value, json};

/// The tool's name, as a `tool_use` and a permission ask carry it.
pub const TOOL: &str = "AskUserQuestion";

/// The option that takes free text.
const OTHER: &str = "Other (type your answer)";
/// The action that closes a multi-select.
const DONE: &str = "Done";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub header: String,
    pub question: String,
    pub options: Vec<Choice>,
    pub multi_select: bool,
}

/// What the person picked for one question: the options' indexes, in order,
/// and the text of `Other…` when they wrote one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    pub picked: Vec<usize>,
    pub other: Option<String>,
}

/// The questions of an `AskUserQuestion` input; empty when it has none.
pub fn parse(input: &Value) -> Vec<Question> {
    let text = |value: &Value| value.as_str().unwrap_or_default().trim().to_string();
    input["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|question| {
            let options: Vec<Choice> = question["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|option| Choice {
                    label: text(&option["label"]),
                    description: text(&option["description"]),
                })
                .filter(|choice| !choice.label.is_empty())
                .collect();
            let asked = text(&question["question"]);
            (!asked.is_empty()).then(|| Question {
                header: text(&question["header"]),
                question: asked,
                options,
                multi_select: question["multiSelect"] == true,
            })
        })
        .collect()
}

/// The `answers` Claude Code reads back: each question's text → the labels
/// picked (and the free text), joined with `, `.
pub fn answers_map(questions: &[Question], answers: &[Answer]) -> Map<String, Value> {
    questions
        .iter()
        .zip(answers)
        .map(|(question, answer)| {
            let mut parts: Vec<&str> = answer
                .picked
                .iter()
                .filter_map(|&index| question.options.get(index))
                .map(|choice| choice.label.as_str())
                .collect();
            parts.extend(answer.other.as_deref());
            (question.question.clone(), Value::String(parts.join(", ")))
        })
        .collect()
}

/// One thing to do to a pane running Claude Code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    /// Loose keys (`1`, `down`, `enter`), in order.
    Press(String),
    /// Text typed into the focused field, never submitted.
    Type(String),
}

/// The keys that give these answers to Claude Code's own question dialog
/// (2.1.3xx): every question is a tab; a single choice is its option's number
/// (which moves on to the next tab), a multi-select toggles each option with
/// its number and leaves with the button under the list (`down` past the
/// last row, the `Other` field, then `enter`); `Other` is reached with `down`
/// from the first row and typed into. More than one question, or a
/// multi-select, ends on the review tab, whose first answer submits.
pub fn keys(questions: &[Question], answers: &[Answer]) -> Vec<Key> {
    let press = |key: &str| Key::Press(key.to_string());
    let mut keys = Vec::new();
    for (question, answer) in questions.iter().zip(answers) {
        let count = question.options.len();
        if question.multi_select {
            for &index in &answer.picked {
                keys.push(press(&(index + 1).to_string()));
            }
            // `Other` is the row after the options: on before its text.
            if answer.other.is_some() {
                keys.push(press(&(count + 1).to_string()));
            }
            keys.extend((0..count).map(|_| press("down")));
            if let Some(text) = &answer.other {
                keys.push(Key::Type(text.clone()));
            }
            keys.push(press("down"));
            keys.push(press("enter"));
            continue;
        }
        match (&answer.other, answer.picked.first()) {
            (Some(text), _) => {
                keys.extend((0..count).map(|_| press("down")));
                keys.push(Key::Type(text.clone()));
                keys.push(press("enter"));
            }
            (None, Some(index)) => keys.push(press(&(index + 1).to_string())),
            (None, None) => keys.push(press("1")),
        }
    }
    let review = questions.len() > 1 || questions.iter().any(|question| question.multi_select);
    if review {
        keys.push(press("enter"));
    }
    keys
}

/// Where the walk through the questions is.
pub enum Step {
    /// Show this dialog and wait for its answer.
    Dialog(Value),
    /// Every question has its answer.
    Done(Vec<Answer>),
    /// The person dismissed it.
    Cancelled,
}

/// The questions being asked, one dialog at a time.
#[derive(Debug, Clone)]
pub struct Asking {
    pub questions: Vec<Question>,
    /// Who asked (a `tool_use` id or a permission request), so the same ask
    /// coming again does not start over.
    pub key: String,
    prefix: String,
    seq: u64,
    index: usize,
    answers: Vec<Answer>,
    /// The options of the dialog on screen, in the order they went out.
    shown: Vec<String>,
    /// The dialog on screen asks for the text of `Other…`.
    typing: bool,
    id: String,
}

impl Asking {
    pub fn new(questions: Vec<Question>, key: String, prefix: &str) -> Self {
        let answers = vec![Answer::default(); questions.len()];
        Self {
            questions,
            key,
            prefix: prefix.to_string(),
            seq: 0,
            index: 0,
            answers,
            shown: Vec::new(),
            typing: false,
            id: String::new(),
        }
    }

    /// The id of the dialog on screen.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The first dialog.
    pub fn start(&mut self) -> Value {
        self.dialog()
    }

    /// The app's answer to the dialog on screen.
    pub fn answer(&mut self, command: &Value) -> Step {
        if command["cancelled"] == true {
            return Step::Cancelled;
        }
        let value = command["value"].as_str().unwrap_or_default();
        let question = &self.questions[self.index];
        let answer = &mut self.answers[self.index];
        if self.typing {
            self.typing = false;
            let text = value.trim();
            match text.is_empty() {
                // No text: back to the options, `Other` off.
                true => answer.other = None,
                false => {
                    answer.other = Some(text.to_string());
                    if !question.multi_select {
                        answer.picked.clear();
                        return self.next();
                    }
                }
            }
            return Step::Dialog(self.dialog());
        }
        let Some(position) = self.shown.iter().position(|option| option == value) else {
            return Step::Dialog(self.dialog());
        };
        let count = question.options.len();
        match (question.multi_select, position) {
            (false, index) if index < count => {
                answer.picked = vec![index];
                answer.other = None;
                self.next()
            }
            (true, index) if index < count => {
                match answer.picked.iter().position(|&picked| picked == index) {
                    Some(at) => {
                        answer.picked.remove(at);
                    }
                    None => {
                        answer.picked.push(index);
                        answer.picked.sort_unstable();
                    }
                }
                Step::Dialog(self.dialog())
            }
            // `Other…`: its text first; a checked one in a multi-select goes off.
            (multi, index) if index == count => {
                if multi && answer.other.is_some() {
                    answer.other = None;
                    return Step::Dialog(self.dialog());
                }
                self.typing = true;
                Step::Dialog(self.dialog())
            }
            // `Done`.
            _ => self.next(),
        }
    }

    fn next(&mut self) -> Step {
        self.index += 1;
        match self.index < self.questions.len() {
            true => Step::Dialog(self.dialog()),
            false => Step::Done(self.answers.clone()),
        }
    }

    fn dialog(&mut self) -> Value {
        self.seq += 1;
        self.id = format!("{}-{}", self.prefix, self.seq);
        let question = &self.questions[self.index];
        let answer = &self.answers[self.index];
        let mut title = match question.header.is_empty() {
            true => question.question.clone(),
            false => format!("{}: {}", question.header, question.question),
        };
        if self.questions.len() > 1 {
            title = format!("({}/{}) {title}", self.index + 1, self.questions.len());
        }
        if self.typing {
            self.shown.clear();
            return json!({
                "type": "extension_ui_request",
                "id": self.id,
                "method": "input",
                "title": title,
                "placeholder": "Your answer",
            });
        }
        let row = |choice: &Choice| match choice.description.is_empty() {
            true => choice.label.clone(),
            false => format!("{} — {}", choice.label, choice.description),
        };
        self.shown = match question.multi_select {
            false => question
                .options
                .iter()
                .map(row)
                .chain([OTHER.to_string()])
                .collect(),
            true => {
                let mark = |on: bool| if on { "[x] " } else { "[ ] " };
                let mut rows: Vec<String> = question
                    .options
                    .iter()
                    .enumerate()
                    .map(|(index, choice)| {
                        format!("{}{}", mark(answer.picked.contains(&index)), row(choice))
                    })
                    .collect();
                let other = match &answer.other {
                    Some(text) => format!("{}Other: {text}", mark(true)),
                    None => format!("{}{OTHER}", mark(false)),
                };
                rows.push(other);
                rows.push(DONE.to_string());
                rows
            }
        };
        json!({
            "type": "extension_ui_request",
            "id": self.id,
            "method": "select",
            "title": title,
            "options": self.shown,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An `AskUserQuestion` call as Claude Code writes it in a transcript.
    fn fixture() -> Value {
        let line = include_str!("../fixtures/ask-user-question.jsonl")
            .lines()
            .find(|line| line.contains(TOOL))
            .unwrap();
        let record: Value = serde_json::from_str(line).unwrap();
        record["message"]["content"][0]["input"].clone()
    }

    fn pick(asking: &mut Asking, step: &Value, starts: &str) -> Step {
        let option = step["options"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .find(|option| option.starts_with(starts))
            .unwrap_or_else(|| panic!("no option {starts} in {step}"))
            .to_string();
        asking.answer(&json!({"id": asking.id(), "value": option}))
    }

    fn dialog(step: Step) -> Value {
        match step {
            Step::Dialog(dialog) => dialog,
            _ => panic!("expected a dialog"),
        }
    }

    #[test]
    fn the_fixture_parses_into_two_questions() {
        let questions = parse(&fixture());
        assert_eq!(questions.len(), 2);
        assert_eq!(questions[0].header, "Database");
        assert_eq!(
            questions[0].question,
            "Which database should the service use?"
        );
        assert!(!questions[0].multi_select);
        assert_eq!(questions[0].options.len(), 3);
        assert_eq!(questions[0].options[1].label, "SQLite");
        assert_eq!(questions[0].options[1].description, "One file, no server");
        assert_eq!(questions[1].header, "Features");
        assert!(questions[1].multi_select);
        assert_eq!(questions[1].options.len(), 4);
    }

    #[test]
    fn both_questions_are_asked_and_answered_exactly() {
        let questions = parse(&fixture());
        let mut asking = Asking::new(questions.clone(), "toolu_1".into(), "gsg-ask-1");
        let first = asking.start();
        assert_eq!(first["method"], "select");
        assert_eq!(
            first["title"],
            "(1/2) Database: Which database should the service use?"
        );
        assert_eq!(
            first["options"],
            json!([
                "PostgreSQL — Full SQL server",
                "SQLite — One file, no server",
                "MySQL — The classic",
                OTHER,
            ])
        );
        let second = dialog(pick(&mut asking, &first, "SQLite"));
        assert_eq!(
            second["title"],
            "(2/2) Features: Which features should ship first?"
        );
        assert_eq!(second["options"][0], "[ ] Auth — Login and sessions");
        assert_eq!(second["options"].as_array().unwrap().last().unwrap(), DONE);
        // Toggle Auth and Search, then Auth off again, then Export on.
        let second = dialog(pick(&mut asking, &second, "[ ] Auth"));
        assert_eq!(second["options"][0], "[x] Auth — Login and sessions");
        let second = dialog(pick(&mut asking, &second, "[ ] Search"));
        let second = dialog(pick(&mut asking, &second, "[x] Auth"));
        let second = dialog(pick(&mut asking, &second, "[ ] Export"));
        // `Other…` asks for its text, then comes back checked.
        let typing = dialog(pick(&mut asking, &second, "[ ] Other"));
        assert_eq!(typing["method"], "input");
        let second = dialog(asking.answer(&json!({"id": asking.id(), "value": "Webhooks"})));
        assert!(
            second["options"]
                .as_array()
                .unwrap()
                .contains(&json!("[x] Other: Webhooks"))
        );
        let Step::Done(answers) = pick(&mut asking, &second, DONE) else {
            panic!("expected the end");
        };
        assert_eq!(
            answers[0],
            Answer {
                picked: vec![1],
                other: None
            }
        );
        assert_eq!(
            answers[1],
            Answer {
                picked: vec![1, 2],
                other: Some("Webhooks".into())
            }
        );

        let map = answers_map(&questions, &answers);
        assert_eq!(map["Which database should the service use?"], "SQLite");
        assert_eq!(
            map["Which features should ship first?"],
            "Search, Export, Webhooks"
        );

        let keys = keys(&questions, &answers);
        let press = |key: &str| Key::Press(key.to_string());
        assert_eq!(
            keys,
            vec![
                // Question 1: option 2, which moves on.
                press("2"),
                // Question 2: toggles 2 and 3, `Other` (5) on, down to it,
                // its text, down to the button and through it.
                press("2"),
                press("3"),
                press("5"),
                press("down"),
                press("down"),
                press("down"),
                press("down"),
                Key::Type("Webhooks".into()),
                press("down"),
                press("enter"),
                // The review tab: submit.
                press("enter"),
            ]
        );
    }

    #[test]
    fn a_single_question_with_other_types_its_text() {
        let questions = parse(&fixture())[..1].to_vec();
        let mut asking = Asking::new(questions.clone(), "t".into(), "q");
        let first = asking.start();
        assert_eq!(
            first["title"],
            "Database: Which database should the service use?"
        );
        let typing = dialog(pick(&mut asking, &first, OTHER));
        assert_eq!(typing["method"], "input");
        let Step::Done(answers) = asking.answer(&json!({"id": asking.id(), "value": "DuckDB"}))
        else {
            panic!("expected the end");
        };
        assert_eq!(
            answers_map(&questions, &answers)["Which database should the service use?"],
            "DuckDB"
        );
        let press = |key: &str| Key::Press(key.to_string());
        assert_eq!(
            keys(&questions, &answers),
            vec![
                press("down"),
                press("down"),
                press("down"),
                Key::Type("DuckDB".into()),
                press("enter")
            ]
        );
    }

    #[test]
    fn a_dismissed_dialog_cancels_the_whole_ask() {
        let mut asking = Asking::new(parse(&fixture()), "t".into(), "q");
        asking.start();
        assert!(matches!(
            asking.answer(&json!({"id": asking.id(), "cancelled": true})),
            Step::Cancelled
        ));
    }
}
