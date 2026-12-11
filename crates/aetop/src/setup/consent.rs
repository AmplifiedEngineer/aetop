// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The questions setup asks, and the `--yes` flag that answers them.

/// Where an answer to a question comes from. The terminal reader and a
/// test's scripted answers both implement it.
pub trait PromptReader {
    /// Shows `question` and returns the line typed, empty for just Enter.
    fn read_answer(&mut self, question: &str) -> String;
}

/// How setup gets an answer: from the user, or from `--yes`.
pub enum Consent<'a> {
    Yes,
    Ask(&'a mut dyn PromptReader),
}

/// The choices shown after a question, with the suggested one in capitals.
const YES_SUGGESTED: &str = "[Y/n]";
const NO_SUGGESTED: &str = "[y/N]";

/// An empty answer takes the suggestion. Anything that is not clearly a yes
/// is a no, so a typo never grants consent.
fn parse_answer(typed: &str, suggested: bool) -> bool {
    match typed.trim().to_ascii_lowercase().as_str() {
        "" => suggested,
        "y" | "yes" => true,
        _ => false,
    }
}

impl Consent<'_> {
    /// The line typed in answer to `question`. `None` under `--yes`, which
    /// takes each question's default.
    pub fn pick(&mut self, question: &str) -> Option<String> {
        match self {
            Consent::Yes => None,
            Consent::Ask(reader) => Some(reader.read_answer(question)),
        }
    }

    /// The answer to `question`, `suggested` when it is left empty. `None`
    /// under `--yes`, because what `--yes` means differs per question and the
    /// caller decides.
    pub fn ask(&mut self, question: &str, suggested: bool) -> Option<bool> {
        match self {
            Consent::Yes => None,
            Consent::Ask(reader) => {
                let hint = if suggested {
                    YES_SUGGESTED
                } else {
                    NO_SUGGESTED
                };
                Some(parse_answer(
                    &reader.read_answer(&format!("{question} {hint}")),
                    suggested,
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Typed(&'static str);

    impl PromptReader for Typed {
        fn read_answer(&mut self, _question: &str) -> String {
            self.0.to_string()
        }
    }

    #[test]
    fn an_answer_is_read_the_way_a_person_types_it() {
        for (typed, suggested, expected) in [
            ("y", false, true),
            ("YES", false, true),
            ("  Yes ", false, true),
            ("n", true, false),
            ("No", true, false),
            ("", true, true),
            ("", false, false),
            ("maybe", true, false),
        ] {
            // Arrange
            let mut reader = Typed(typed);
            let mut consent = Consent::Ask(&mut reader);

            // Act
            let answer = consent.ask("Go on?", suggested);

            // Assert
            assert_eq!(
                answer,
                Some(expected),
                "typed {typed:?}, suggested {suggested}"
            );
        }
    }

    #[test]
    fn yes_answers_nothing_so_each_caller_decides() {
        // Arrange
        let mut consent = Consent::Yes;

        // Act
        let answer = consent.ask("Go on?", true);

        // Assert
        assert_eq!(answer, None);
    }
}
