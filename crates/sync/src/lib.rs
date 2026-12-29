// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Usage sync: pushes and pulls opt-in usage data to and from a remote SQL
//! database behind the [`transport::Transport`] trait. Turso over SQL-over-HTTP
//! is the first backend. The transport is the only layer that touches the
//! network, and nothing runs unless the caller's settings name a remote.

pub mod cli;
pub mod local_schema;
pub mod names;
pub mod privacy;
pub mod pull;
pub mod purge;
pub mod push;
pub mod remote;
pub mod session;
pub mod settings;
pub mod store;
pub mod sync_cmd;
pub mod tables;
pub mod token;
pub mod transport;
