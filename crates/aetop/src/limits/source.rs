// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Where a harness's limit readings come from.

use super::store::LimitRow;
use crate::util::time::Clock;

pub trait LimitsSource: Send {
    /// The readings this source finds now, none when it finds nothing. A
    /// failure is not an error: the next source in the harness's order is tried.
    fn read(&self, clock: &dyn Clock) -> Vec<LimitRow>;
}
