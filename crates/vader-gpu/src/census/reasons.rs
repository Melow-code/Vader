//! Why work was refused, each reason said once.
//!
//! Forced by the title: one call (a draw) can be refused for many reasons,
//! and the first Windows run must name all of them, not the first. The
//! census says a *call* once; this says a *reason* once, counts it, and
//! lists them with their counts in the report. Reasons carry names and
//! shapes (programs, formats, sizes) and no addresses that change from
//! frame to frame, so that they stay few.

use std::collections::BTreeMap;
use std::sync::Mutex;

/// Reasons kept apart; more are counted together.
const MOST: usize = 256;

#[derive(Default)]
struct Book {
    reasons: BTreeMap<String, u64>,
    beyond: u64,
}

static BOOK: Mutex<Option<Book>> = Mutex::new(None);

fn note(book: &mut Book, reason: String) -> Option<u64> {
    if let Some(count) = book.reasons.get_mut(&reason) {
        *count += 1;
        return Some(*count);
    }
    if book.reasons.len() >= MOST {
        book.beyond += 1;
        return None;
    }
    book.reasons.insert(reason, 1);
    Some(1)
}

/// `what` (a draw, a clear, a view) was refused because of `why`: said the
/// first time, counted after. Whether this was the first time.
pub fn refused(what: &str, why: &str) -> bool {
    let reason = format!("{what}: {why}");
    let mut book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    let first = note(book.get_or_insert_with(Book::default), reason) == Some(1);
    if first {
        tracing::error!(what, why, "REFUSED by vader-gpu (said once for this reason; counted after)");
    }
    first
}

/// Something was done in another way than asked, harmlessly: said once.
pub fn noted(what: &str, why: &str) {
    let reason = format!("note, {what}: {why}");
    let mut book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    if note(book.get_or_insert_with(Book::default), reason) == Some(1) {
        tracing::warn!(what, why, "vader-gpu: done differently (said once for this reason; counted after)");
    }
}

/// Every reason so far with its count, the most frequent first.
pub fn report() -> Vec<(String, u64)> {
    let book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(book) = book.as_ref() else {
        return Vec::new();
    };
    let mut reasons: Vec<(String, u64)> = book.reasons.iter().map(|(r, n)| (r.clone(), *n)).collect();
    if book.beyond > 0 {
        reasons.push(("reasons past the kept ones".to_owned(), book.beyond));
    }
    reasons.sort_by_key(|r| std::cmp::Reverse(r.1));
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_reason_is_first_once_and_counted() {
        let mut book = Book::default();
        assert_eq!(note(&mut book, "a draw: no".to_owned()), Some(1));
        assert_eq!(note(&mut book, "a draw: no".to_owned()), Some(2));
        assert_eq!(note(&mut book, "a draw: other".to_owned()), Some(1));
        for i in 0..MOST {
            note(&mut book, format!("{i}"));
        }
        assert_eq!(book.reasons.len(), MOST);
        assert_eq!(book.beyond, 2);
    }

    #[test]
    fn the_report_has_the_reasons_of_this_process() {
        assert!(refused("a test", "the only time"));
        assert!(!refused("a test", "the only time"));
        assert!(report().contains(&("a test: the only time".to_owned(), 2)));
    }
}
