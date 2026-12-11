// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What every setup test shares: a scratch home, scripted answers and a
//! fixed clock. None of it reaches a real harness file.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

use super::consent::PromptReader;
use crate::collector::{self, State};
use crate::run::Paths;
use crate::util::scratch_dir;
use crate::util::time::Clock;

pub(crate) struct Fixed;

impl Clock for Fixed {
    fn now_secs(&self) -> i64 {
        1_765_000_000
    }
}

/// Scripted answers. A question with no answer left fails the test.
#[derive(Default)]
pub(crate) struct Script {
    answers: VecDeque<String>,
    pub(crate) asked: Vec<String>,
}

impl Script {
    pub(crate) fn new(answers: &[&str]) -> Self {
        Self {
            answers: answers.iter().map(|a| (*a).to_string()).collect(),
            asked: Vec::new(),
        }
    }
}

impl PromptReader for Script {
    fn read_answer(&mut self, question: &str) -> String {
        self.asked.push(question.to_string());
        self.answers
            .pop_front()
            .unwrap_or_else(|| panic!("no answer left for: {question}"))
    }
}

pub(crate) fn scratch_home(tag: &str) -> PathBuf {
    let home = scratch_dir(tag);
    fs::create_dir_all(&home).expect("create the scratch home");
    home
}

pub(crate) fn put(home: &Path, rel: &str, text: &str) -> PathBuf {
    let path = home.join(rel);
    fs::create_dir_all(path.parent().expect("a parent")).expect("create the folder");
    fs::write(&path, text).expect("write the file");
    path
}

/// Records the collector `port` and `token` in a scratch home, so a setup run
/// never starts a port search or reads the real home.
pub(crate) fn seed_collector_state(home: &Path, port: u16, token: &str) {
    let state = State {
        port,
        token: token.to_string(),
        ..State::default()
    };
    let path = collector::state_path(&Paths::from_home(home));
    fs::create_dir_all(path.parent().expect("a parent")).expect("create the data folder");
    fs::write(path, serde_json::to_vec(&state).expect("encode")).expect("write collector.json");
}
