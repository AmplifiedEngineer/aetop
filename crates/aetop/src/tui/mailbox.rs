// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The link from the background worker to the screen. It holds the newest
//! view and the newest progress only. A terminal that stops reading output
//! blocks the screen thread for as long as it likes, and a queue would grow
//! by one snapshot per refresh all that time.

use super::worker::Update;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Default)]
struct Slots {
    /// The newest snapshot or error.
    view: Option<Update>,
    /// The newest read progress.
    progress: Option<Update>,
}

pub(super) struct Sender(Arc<Mutex<Slots>>);

pub(super) struct Receiver(Arc<Mutex<Slots>>);

/// The receiver is gone, so nobody will read another update.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Closed;

pub(super) fn mailbox() -> (Sender, Receiver) {
    let slots = Arc::new(Mutex::new(Slots::default()));
    (Sender(slots.clone()), Receiver(slots))
}

fn lock(slots: &Mutex<Slots>) -> MutexGuard<'_, Slots> {
    slots.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Sender {
    /// Leaves `update` for the receiver, in place of an older one of its kind.
    pub(super) fn send(&self, update: Update) -> Result<(), Closed> {
        // The receiver holds the only other reference.
        if Arc::strong_count(&self.0) == 1 {
            return Err(Closed);
        }
        let mut slots = lock(&self.0);
        let slot = match update {
            Update::Indexing(_) => &mut slots.progress,
            Update::Data(_) | Update::Error(_) => &mut slots.view,
        };
        let old = slot.replace(update);
        drop(slots);
        // Freed after the unlock, so a large snapshot never holds up the screen.
        drop(old);
        Ok(())
    }
}

impl Receiver {
    /// The next unread update, or `None` when everything was read.
    pub(super) fn try_recv(&self) -> Option<Update> {
        let mut slots = lock(&self.0);
        slots.progress.take().or_else(|| slots.view.take())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(text: &str) -> Update {
        Update::Error(text.to_string())
    }

    #[test]
    fn a_receiver_that_does_not_read_keeps_only_the_newest_view_and_progress() {
        // Arrange
        let (tx, rx) = mailbox();

        // Act
        for n in 0..100 {
            tx.send(Update::Indexing(Some((n, 100)))).unwrap();
            tx.send(error(&n.to_string())).unwrap();
        }

        // Assert
        assert!(matches!(
            rx.try_recv(),
            Some(Update::Indexing(Some((99, 100))))
        ));
        assert!(matches!(rx.try_recv(), Some(Update::Error(e)) if e == "99"));
        assert!(rx.try_recv().is_none());
    }

    #[test]
    fn sending_fails_once_the_receiver_is_gone() {
        let (tx, rx) = mailbox();
        drop(rx);
        assert_eq!(tx.send(error("late")), Err(Closed));
    }
}
