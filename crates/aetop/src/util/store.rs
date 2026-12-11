// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The one place the tool reaches SQLite. The wrapper lives in `aetop-sync`,
//! which `aetop` depends on and which cannot depend back, so both crates share
//! one set of names.

pub use aetop_sync::store::*;
