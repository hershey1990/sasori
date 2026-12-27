use crate::{Terminal, TerminalId};
use std::collections::HashMap;

/// The row a change touched, so views update only that row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Inserted(usize),
    Updated(usize),
    Removed(usize),
}

/// Live terminals in the order the core reported them.
#[derive(Default, Debug)]
pub struct TerminalStore {
    rows: Vec<Terminal>,
    index: HashMap<TerminalId, usize>,
}

impl TerminalStore {
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn get(&self, row: usize) -> Option<&Terminal> {
        self.rows.get(row)
    }

    pub fn position(&self, id: &TerminalId) -> Option<usize> {
        self.index.get(id).copied()
    }

    pub fn contains(&self, id: &TerminalId) -> bool {
        self.index.contains_key(id)
    }

    /// Replaces everything, after a (re)subscription or missed events.
    pub fn reset(&mut self, terminals: Vec<Terminal>) {
        self.rows.clear();
        self.index.clear();
        for terminal in terminals {
            self.upsert(terminal);
        }
    }

    /// None when nothing visible changed.
    pub fn upsert(&mut self, terminal: Terminal) -> Option<Change> {
        match self.position(&terminal.id) {
            Some(row) if self.rows[row] == terminal => None,
            Some(row) => {
                self.rows[row] = terminal;
                Some(Change::Updated(row))
            }
            None => {
                let row = self.rows.len();
                self.index.insert(terminal.id.clone(), row);
                self.rows.push(terminal);
                Some(Change::Inserted(row))
            }
        }
    }

    pub fn remove(&mut self, id: &TerminalId) -> Option<Change> {
        let row = self.index.remove(id)?;
        self.rows.remove(row);
        for (at, terminal) in self.rows.iter().enumerate().skip(row) {
            self.index.insert(terminal.id.clone(), at);
        }
        Some(Change::Removed(row))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal(id: &str, title: &str) -> Terminal {
        Terminal { id: TerminalId::new(id), name: None, title: title.into(), program: String::new(), cwd: String::new(), status: None, parent: None, activity_ms: None }
    }

    #[test]
    fn a_tick_updates_only_its_row_and_repeats_change_nothing() {
        let mut store = TerminalStore::default();
        store.reset(vec![terminal("t1", "a"), terminal("t2", "b")]);
        assert_eq!(store.upsert(terminal("t2", "c")), Some(Change::Updated(1)));
        assert_eq!(store.upsert(terminal("t2", "c")), None);
        assert_eq!(store.upsert(terminal("t3", "d")), Some(Change::Inserted(2)));
    }

    #[test]
    fn removal_keeps_later_rows_addressable() {
        let mut store = TerminalStore::default();
        store.reset(vec![terminal("t1", ""), terminal("t2", ""), terminal("t3", "")]);
        assert_eq!(store.remove(&TerminalId::new("t1")), Some(Change::Removed(0)));
        assert_eq!(store.position(&TerminalId::new("t3")), Some(1));
        assert_eq!(store.remove(&TerminalId::new("t1")), None);
        assert_eq!(store.len(), 2);
    }
}
