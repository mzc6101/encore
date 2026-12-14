//! A source of now-playing snapshots. Backends report through a `Reporter` into the store's message queue.

use crate::models::{Command, Snapshot};
use crate::store::Msg;
use std::sync::mpsc::Sender;

pub trait Backend: Send {
    fn start(&self);
    fn stop(&self);
    fn send(&self, command: Command);
}

#[derive(Clone)]
pub struct Reporter {
    pub index: usize,
    pub tx: Sender<Msg>,
}

impl Reporter {
    pub fn report(&self, snapshot: Snapshot) {
        let _ = self.tx.send(Msg::Backend { index: self.index, snapshot });
    }
}
