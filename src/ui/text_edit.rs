use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use crate::{InputState, runtime::input::TextEditInput};

/// Failure to read or write text in a clipboard.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct UiClipboardError(String);

impl UiClipboardError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

/// Text clipboard used by the single-line editor.
pub trait UiClipboard {
    fn get_text(&mut self) -> Result<String, UiClipboardError>;
    fn set_text(&mut self, text: &str) -> Result<(), UiClipboardError>;
}

/// Clipboard for the desktop session. Keep this value alive so copied text
/// remains available on systems where the source process owns the clipboard.
#[derive(Default)]
pub struct SystemClipboard {
    clipboard: Option<arboard::Clipboard>,
}

impl SystemClipboard {
    fn clipboard(&mut self) -> Result<&mut arboard::Clipboard, UiClipboardError> {
        if self.clipboard.is_none() {
            self.clipboard = Some(arboard::Clipboard::new().map_err(clipboard_error)?);
        }
        Ok(self.clipboard.as_mut().expect("clipboard initialized"))
    }
}

impl UiClipboard for SystemClipboard {
    fn get_text(&mut self) -> Result<String, UiClipboardError> {
        self.clipboard()?.get_text().map_err(clipboard_error)
    }

    fn set_text(&mut self, text: &str) -> Result<(), UiClipboardError> {
        self.clipboard()?.set_text(text).map_err(clipboard_error)
    }
}

fn clipboard_error(error: arboard::Error) -> UiClipboardError {
    UiClipboardError::new(error.to_string())
}

/// Result of applying the current frame's edit commands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UiTextEditResponse {
    pub changed: bool,
    pub submitted: bool,
    pub clipboard_failed: bool,
}

/// A single-line editor whose caret and selection stay on Unicode grapheme
/// boundaries. Offsets are UTF-8 byte indices into [Self::text].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UiTextEditState {
    text: String,
    anchor: usize,
    caret: usize,
}

impl UiTextEditState {
    pub fn new(text: impl Into<String>) -> Self {
        let mut text = text.into();
        text.retain(single_line);
        let caret = text.len();
        Self {
            text,
            anchor: caret,
            caret,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    /// Move to the last grapheme boundary at or before the supplied byte
    /// offset. Set `extend` to preserve the selection anchor.
    pub fn set_caret(&mut self, byte: usize, extend: bool) {
        let byte = byte.min(self.text.len());
        self.caret = boundaries(&self.text)
            .take_while(|&boundary| boundary <= byte)
            .last()
            .unwrap_or(0);
        if !extend {
            self.anchor = self.caret;
        }
    }

    /// Apply ordered keyboard edits. Call once per variable frame for the
    /// focused field. Successful cut deletes the selection, clipboard
    /// failures leave it intact.
    pub fn update(
        &mut self,
        input: &InputState,
        clipboard: &mut (impl UiClipboard + ?Sized),
    ) -> UiTextEditResponse {
        let mut response = UiTextEditResponse::default();
        for edit in input.text_edits() {
            match edit {
                TextEditInput::Commit(text) => {
                    response.changed |= self.insert(text);
                }
                TextEditInput::Backspace => response.changed |= self.delete(false),
                TextEditInput::Delete => response.changed |= self.delete(true),
                TextEditInput::Left(extend) => self.move_horizontal(false, *extend),
                TextEditInput::Right(extend) => self.move_horizontal(true, *extend),
                TextEditInput::Home(extend) => self.set_caret(0, *extend),
                TextEditInput::End(extend) => self.set_caret(self.text.len(), *extend),
                TextEditInput::SelectAll => {
                    self.anchor = 0;
                    self.caret = self.text.len();
                }
                TextEditInput::Copy | TextEditInput::Cut => {
                    let selection = self.selection();
                    if !selection.is_empty() {
                        if clipboard.set_text(&self.text[selection]).is_err() {
                            response.clipboard_failed = true;
                        } else if matches!(edit, TextEditInput::Cut) {
                            response.changed |= self.delete(true);
                        }
                    }
                }
                TextEditInput::Paste => match clipboard.get_text() {
                    Ok(text) => response.changed |= self.insert(&text),
                    Err(_) => response.clipboard_failed = true,
                },
                TextEditInput::Submit => response.submitted = true,
            }
        }
        response
    }

    fn insert(&mut self, value: &str) -> bool {
        let value: String = value.chars().filter(|&ch| single_line(ch)).collect();
        !value.is_empty() && self.replace(self.selection(), &value)
    }

    fn delete(&mut self, forward: bool) -> bool {
        let mut range = self.selection();
        if range.is_empty() {
            if forward {
                range.end = self.adjacent(true);
            } else {
                range.start = self.adjacent(false);
            }
        }
        self.replace(range, "")
    }

    fn replace(&mut self, range: Range<usize>, value: &str) -> bool {
        let desired = range.start + value.len();
        let changed = &self.text[range.clone()] != value;
        if changed {
            self.text.replace_range(range, value);
        }
        // Editing can join adjacent codepoints into a single grapheme.
        let caret = boundaries(&self.text)
            .find(|&offset| offset >= desired)
            .unwrap_or(self.text.len());
        self.caret = caret;
        self.anchor = caret;
        changed
    }

    fn adjacent(&self, forward: bool) -> usize {
        if forward {
            boundaries(&self.text)
                .find(|&offset| offset > self.caret)
                .unwrap_or(self.caret)
        } else {
            boundaries(&self.text)
                .take_while(|&offset| offset < self.caret)
                .last()
                .unwrap_or(self.caret)
        }
    }

    fn move_horizontal(&mut self, forward: bool, extend: bool) {
        let selection = self.selection();
        let next = if !extend && !selection.is_empty() {
            if forward {
                selection.end
            } else {
                selection.start
            }
        } else {
            self.adjacent(forward)
        };
        self.set_caret(next, extend);
    }
}

fn boundaries(text: &str) -> impl Iterator<Item = usize> + '_ {
    text.grapheme_indices(true)
        .map(|(index, _)| index)
        .chain(std::iter::once(text.len()))
}

fn single_line(ch: char) -> bool {
    !ch.is_control() && !matches!(ch, '\u{2028}' | '\u{2029}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Clipboard {
        value: String,
        unavailable: bool,
    }

    impl UiClipboard for Clipboard {
        fn get_text(&mut self) -> Result<String, UiClipboardError> {
            if self.unavailable {
                return Err(UiClipboardError::new("unavailable"));
            }
            Ok(self.value.clone())
        }

        fn set_text(&mut self, text: &str) -> Result<(), UiClipboardError> {
            if self.unavailable {
                return Err(UiClipboardError::new("unavailable"));
            }
            self.value = text.to_owned();
            Ok(())
        }
    }

    #[test]
    fn reordered_caret_and_delete_never_split_combining_or_emoji_clusters() {
        let mut editor = UiTextEditState::new("e\u{301}👩‍💻Я");
        let mut input = InputState::new(vec![]);
        input.push_text_edit(TextEditInput::Left(false));
        input.push_text_edit(TextEditInput::Left(true));
        input.push_text_edit(TextEditInput::Delete);
        editor.update(&input, &mut Clipboard::default());
        assert_eq!(editor.text(), "e\u{301}Я");
        assert_eq!(editor.caret(), "e\u{301}".len());
        input.finish_frame();
        input.push_backspace();
        editor.update(&input, &mut Clipboard::default());
        assert_eq!(editor.text(), "Я");
        assert_eq!(editor.caret(), 0);
    }

    #[test]
    fn editor_receives_complete_commit_after_legacy_buffer_fills() {
        let mut input = InputState::new(vec![]);
        let mut editor = UiTextEditState::default();
        let commit = "Я".repeat(300);
        input.push_text(&commit);
        input.push_backspace();
        input.push_text("猫");
        assert_eq!(input.text().len(), 256);
        assert!(editor.update(&input, &mut Clipboard::default()).changed);
        assert_eq!(editor.text(), format!("{}猫", "Я".repeat(299)));
    }

    #[test]
    fn clipboard_respects_selection_and_does_not_cut_on_failure() {
        let mut editor = UiTextEditState::new("Привет");
        let mut input = InputState::new(vec![]);
        let mut clipboard = Clipboard {
            unavailable: true,
            ..Default::default()
        };
        input.push_text_edit(TextEditInput::SelectAll);
        input.push_text_edit(TextEditInput::Cut);
        assert!(editor.update(&input, &mut clipboard).clipboard_failed);
        assert_eq!(editor.selection(), 0.."Привет".len());
        assert_eq!(editor.text(), "Привет");
        clipboard.unavailable = false;
        assert!(editor.update(&input, &mut clipboard).changed);
        assert_eq!(editor.text(), "");
        assert_eq!(clipboard.value, "Привет");

        input.finish_frame();
        clipboard.value = "23\n45\u{2028}6".into();
        input.push_text_edit(TextEditInput::Paste);
        input.push_text("Д");
        input.push_text_edit(TextEditInput::Submit);
        let result = editor.update(&input, &mut clipboard);
        assert!(result.changed && result.submitted && !result.clipboard_failed);
        assert_eq!(editor.text(), "23456Д");
    }

    #[test]
    fn replacing_selection_keeps_caret_on_newly_joined_cluster() {
        let mut editor = UiTextEditState::new("a");
        editor.set_caret(0, false);
        assert!(editor.insert("👩‍"));
        assert_eq!(editor.caret(), "👩‍".len());
        assert!(editor.insert("💻"));
        editor.set_caret("👩".len(), false);
        assert_eq!(editor.caret(), 0);
    }
}
