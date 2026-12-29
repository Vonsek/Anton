//! The window is gone although nobody closed it: the graphics of the computer stopped for a moment,
//! or something crashed while it was drawn. Anton starts again by himself, so that the work goes on.
use std::ffi::OsString;
use std::process::{Command, Stdio};

/// Tells the next Anton when the window was lost. It is kept nowhere else, so a full disk cannot
/// make him start again and again.
const ARGUMENT: &str = "--window-lost=";
/// A window that is lost again before this has a reason that a new start does not take away.
const AGAIN_AFTER_MS: u64 = 10 * 60_000;

pub(crate) const STARTED_AGAIN: &str = "Anton's window closed by itself, so he started again.";
const TWICE: &str = "Anton's window closed by itself twice in a short time. The computer's graphics can be the reason. Restart the computer and open Anton again.";

/// When the window before this one was lost, if that is why Anton starts now.
pub(crate) fn lost_at(arguments: impl IntoIterator<Item = OsString>) -> Option<i64> {
    arguments.into_iter().find_map(|argument| argument.to_str()?.strip_prefix(ARGUMENT)?.parse().ok())
}

/// The error that ended the window. A crash in it counts too, or Anton would be gone without a word.
pub(crate) fn error_of(window: impl FnOnce() -> eframe::Result<()>) -> Option<String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(window)) {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(error.to_string()),
        Err(crash) => Some(match (crash.downcast_ref::<String>(), crash.downcast_ref::<&str>()) {
            (Some(text), _) => text.clone(),
            (_, Some(text)) => (*text).to_owned(),
            _ => "crash".to_owned(),
        }),
    }
}

/// What to tell the owner, or nothing when Anton should start again by himself.
pub(crate) fn told(error: String, was_open: bool, before: Option<i64>, now: i64) -> Option<String> {
    if !was_open {
        return Some(error);
    }
    before.is_some_and(|at| now.abs_diff(at) < AGAIN_AFTER_MS).then(|| TWICE.to_owned())
}

/// The new Anton waits until this one has ended.
pub(crate) fn start_again(now: i64) -> std::io::Result<()> {
    // The error output goes to a pipe that ends with this process.
    Command::new(std::env::current_exe()?).arg(format!("{ARGUMENT}{now}"))
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lost() -> eframe::Result<()> {
        Err(eframe::Error::AppCreation("the graphics stopped".into()))
    }

    #[test]
    fn a_window_that_is_lost_starts_anton_again_but_never_over_and_over() {
        let start = 1_800_000_000_000;
        let error = || error_of(lost).unwrap();
        assert_eq!(told(error(), true, None, start), None);
        // The new Anton knows it from his arguments alone.
        let before = lost_at(["anton.exe".into(), format!("{ARGUMENT}{start}").into()]);
        assert_eq!(before, Some(start));
        assert_eq!(told(error(), true, before, start + 1_000).as_deref(), Some(TWICE));
        // The clock can have been put back.
        assert_eq!(told(error(), true, before, start - 1_000).as_deref(), Some(TWICE));
        assert_eq!(told(error(), true, before, start + AGAIN_AFTER_MS as i64), None, "it worked for long, so it is a new error");
        for other in ["--window-lost=", "--window-lost=soon", "--other", ""] {
            assert_eq!(lost_at([other.into()]), None);
        }
    }

    #[test]
    fn a_window_that_never_opened_says_why() {
        assert!(told(error_of(lost).unwrap(), false, None, 1).unwrap().contains("the graphics stopped"));
    }

    #[test]
    fn a_crash_in_the_window_is_an_error_and_an_ordinary_end_is_not() {
        assert_eq!(error_of(|| Ok(())), None);
        assert_eq!(error_of(|| panic!("a row without an end")).as_deref(), Some("a row without an end"));
        let row = 7;
        assert_eq!(error_of(|| panic!("row {row}")).as_deref(), Some("row 7"));
    }

    #[test]
    fn both_texts_are_in_the_language_of_the_owner() {
        for text in [STARTED_AGAIN, TWICE] {
            assert_ne!(crate::language::Words::new("sv").text(text), text);
        }
    }
}
