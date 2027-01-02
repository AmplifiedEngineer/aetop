// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Turns SIGTERM and SIGHUP into a request to end the view, so the terminal is
//! restored first.

use std::io;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

const NO_SIGNAL: i32 = 0;

/// The signal that asked the view to end, if any.
#[derive(Clone, Default)]
pub(super) struct Stop(Arc<AtomicI32>);

impl Stop {
    /// Watches for the signals until the process ends. The receiver gets a
    /// message for each one.
    pub(super) fn watch() -> io::Result<(Self, Receiver<()>)> {
        let stop = Self::default();
        let (sender, requests) = mpsc::channel();
        listen(stop.clone(), sender)?;
        Ok((stop, requests))
    }

    pub(super) fn requested(&self) -> bool {
        self.signal() != NO_SIGNAL
    }

    fn signal(&self) -> i32 {
        self.0.load(Ordering::SeqCst)
    }

    /// Ends the process the way the signal would have, so whoever sent it sees
    /// the usual status. Does nothing when no signal came.
    pub(super) fn end_process(&self) {
        #[cfg(unix)]
        if self.requested() {
            let _ = signal_hook::low_level::emulate_default_handler(self.signal());
        }
    }
}

#[cfg(unix)]
fn listen(stop: Stop, sender: Sender<()>) -> io::Result<()> {
    use signal_hook::consts::{SIGHUP, SIGTERM};

    let mut signals = signal_hook::iterator::Signals::new([SIGHUP, SIGTERM])?;
    std::thread::spawn(move || {
        for signal in signals.forever() {
            stop.0.store(signal, Ordering::SeqCst);
            let _ = sender.send(());
        }
    });
    Ok(())
}

#[cfg(not(unix))]
fn listen(_stop: Stop, _sender: Sender<()>) -> io::Result<()> {
    Ok(())
}
