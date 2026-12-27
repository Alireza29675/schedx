use std::sync::Mutex;

use anyhow::Result;

use crate::model::run_record::RunRecord;
use crate::store::history::{self, Position};

/// The run history in memory. The open dashboard asks for it every few
/// seconds; this way only new records are read.
#[derive(Default)]
pub struct HistoryCache {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Oldest first, as in the file.
    records: Vec<RunRecord>,
    position: Position,
}

impl HistoryCache {
    /// Look at the up-to-date records, oldest first.
    pub fn with<T>(&self, look: impl FnOnce(&[RunRecord]) -> T) -> Result<T> {
        let mut state = self.state.lock().expect("no panics while locked");
        let State { records, position } = &mut *state;
        history::read_new(position, records)?;
        Ok(look(records))
    }
}
