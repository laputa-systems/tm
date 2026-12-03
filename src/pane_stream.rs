use std::collections::VecDeque;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, Weak};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::model::Size;
use crate::terminal::{CheckpointCut, PaneTerminal, TerminalCheckpointV1, TerminalControl};

const CHUNK: usize = 16 * 1024;
const JOURNAL: usize = 4 * 1024 * 1024;
const LIVE: usize = 1024 * 1024;
const AGGREGATE: usize = 128 * 1024 * 1024;
const OBSERVERS: usize = 32;
const WIRE: usize = 9 * CHUNK;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Refusal {
    Busy,
    Limit,
    SnapshotTooLarge,
    ResyncRequired,
    Ended,
    UnsupportedBackend,
    Lagged,
    Budget,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Termination {
    Budget,
    Lagged,
    PaneGone { drained: bool },
    ServerShutdown,
}

impl std::fmt::Display for Termination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for Termination {}

struct Reservation {
    used: Arc<AtomicUsize>,
    bytes: usize,
}

struct ObserverLease {
    _wire: Reservation,
    _slot: Reservation,
}

impl Reservation {
    fn take(used: &Arc<AtomicUsize>, bytes: usize, limit: usize) -> Result<Self, Refusal> {
        used.try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            n.checked_add(bytes).filter(|&total| total <= limit)
        }).map_err(|_| Refusal::Limit)?;
        Ok(Self { used: Arc::clone(used), bytes })
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

pub(crate) struct Admission {
    used: Arc<AtomicUsize>,
    observers: Arc<AtomicUsize>,
    constructing: Arc<AtomicUsize>,
    limit: usize,
    journal: usize,
    live: usize,
}

impl Default for Admission {
    fn default() -> Self {
        Self {
            used: Arc::new(AtomicUsize::new(0)),
            observers: Arc::new(AtomicUsize::new(0)),
            constructing: Arc::new(AtomicUsize::new(0)),
            limit: AGGREGATE,
            journal: JOURNAL,
            live: LIVE,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Output(Box<[u8]>),
    Control(TerminalControl),
    Resize(Size, Option<usize>),
    HistoryPolicy(usize),
    End { drained: bool },
}

struct Record {
    before: CheckpointCut,
    after: CheckpointCut,
    event: Event,
    _charge: Reservation,
}

pub(crate) struct Delivery {
    record: Arc<Record>,
    _charge: Reservation,
    _lease: Arc<ObserverLease>,
}

impl Delivery {
    pub(crate) fn start(&self) -> u64 {
        self.record.before.byte_offset
    }

    pub(crate) fn event(&self) -> &Event {
        &self.record.event
    }

    pub(crate) fn cut(&self) -> CheckpointCut {
        self.record.after
    }
}

pub(crate) struct Snapshot {
    checkpoint: TerminalCheckpointV1,
    history_limit: usize,
    observer: Arc<Mutex<Observer>>,
    _backing: Reservation,
    _slot: Reservation,
    _wire: Reservation,
    _lease: Arc<ObserverLease>,
}

impl Snapshot {
    pub(crate) fn history_limit(&self) -> usize {
        self.history_limit
    }

    pub(crate) fn cut(&self) -> CheckpointCut {
        self.checkpoint.cut()
    }

    pub(crate) fn encode(self, mut send: impl FnMut(&[u8]) -> bool) -> Result<(), Refusal> {
        let mut chunk = Vec::with_capacity(CHUNK);
        let cancellation = || self.observer.lock().unwrap().cancelled;
        let mut send_failed = false;
        let mut flush = |chunk: &[u8]| {
            if cancellation().is_some() {
                return None;
            }
            send_failed = !send(chunk);
            (!send_failed && cancellation().is_none()).then_some(())
        };
        let result = self.checkpoint.write(&mut |mut part| {
            while !part.is_empty() {
                let (prefix, suffix) = part.split_at(part.len().min(CHUNK - chunk.len()));
                chunk.extend_from_slice(prefix);
                part = suffix;
                if chunk.len() == CHUNK {
                    flush(&chunk)?;
                    chunk.clear();
                }
            }
            Some(())
        });
        if result.is_none() {
            return Err(cancellation().unwrap_or(if send_failed { Refusal::ResyncRequired } else { Refusal::SnapshotTooLarge }));
        }
        if !chunk.is_empty() && flush(&chunk).is_none() {
            return Err(cancellation().unwrap_or(Refusal::ResyncRequired));
        }
        Ok(())
    }
}

struct Observer {
    next: CheckpointCut,
    queued: usize,
    live: Arc<AtomicUsize>,
    cancelled: Option<Refusal>,
    wake: Option<UnixStream>,
}

impl Observer {
    fn wake(&self) {
        if let Some(mut socket) = self.wake.as_ref() {
            let _ = socket.write(&[1]);
        }
    }

    fn cancel(&mut self, reason: Refusal) {
        self.cancelled.get_or_insert(reason);
        self.wake();
    }
}

struct Journal {
    records: VecDeque<Arc<Record>>,
    observers: Vec<Weak<Mutex<Observer>>>,
    bytes: usize,
    valid: bool,
    limit: usize,
    live_limit: usize,
    aggregate: Arc<AtomicUsize>,
    aggregate_limit: usize,
    _metadata: Reservation,
}

impl Journal {
    fn evict(&mut self) {
        if let Some(record) = self.records.pop_front() {
            let oldest = record.after.sequence;
            self.bytes -= record._charge.bytes;
            self.observers.retain(|entry| {
                let Some(entry) = entry.upgrade() else { return false };
                let mut observer = entry.lock().unwrap();
                if observer.next.sequence < oldest {
                    observer.cancel(Refusal::Lagged);
                    return false;
                }
                true
            });
        }
    }

    fn append(&mut self, before: CheckpointCut, after: CheckpointCut, bytes: usize, event: impl FnOnce() -> Event) {
        if !self.valid {
            return;
        }
        let charge = bytes + size_of::<Record>() + 2 * size_of::<usize>() + 4 * size_of::<Arc<Record>>();
        self.observers.retain(|entry| {
            let Some(entry) = entry.upgrade() else { return false };
            let mut observer = entry.lock().unwrap();
            let total = observer.queued.saturating_add(charge).saturating_add(observer.live.load(Ordering::Acquire));
            if total > self.live_limit {
                observer.cancel(Refusal::Lagged);
                return false;
            }
            observer.queued += charge;
            true
        });
        if self.observers.is_empty() {
            self.invalidate(Refusal::Lagged);
            return;
        }
        while self.bytes + charge > self.limit && !self.records.is_empty() {
            self.evict();
        }
        if self.bytes + charge > self.limit || self.observers.is_empty() {
            self.invalidate(Refusal::Lagged);
            return;
        }
        let Ok(reservation) = Reservation::take(&self.aggregate, charge, self.aggregate_limit) else {
            self.invalidate(Refusal::Budget);
            return;
        };
        self.records.push_back(Arc::new(Record { before, after, event: event(), _charge: reservation }));
        self.bytes += charge;
        for observer in self.observers.iter().filter_map(Weak::upgrade) {
            observer.lock().unwrap().wake();
        }
    }

    fn invalidate(&mut self, reason: Refusal) {
        self.valid = false;
        for entry in self.observers.drain(..).filter_map(|entry| entry.upgrade()) {
            entry.lock().unwrap().cancel(reason);
        }
        self.records = VecDeque::new();
        self.bytes = 0;
    }
}

pub(crate) struct Subscription {
    journal: Arc<Mutex<Journal>>,
    observer: Arc<Mutex<Observer>>,
    lease: Arc<ObserverLease>,
}

impl Subscription {
    pub(crate) fn set_wake(&mut self, wake: UnixStream) {
        self.observer.lock().unwrap().wake = Some(wake);
    }

    pub(crate) fn reserve_wire(&self) -> Result<impl Drop + use<>, Refusal> {
        let journal = self.journal.lock().unwrap();
        let observer = self.observer.lock().unwrap();
        if let Some(reason) = observer.cancelled {
            return Err(reason);
        }
        if observer.queued + observer.live.load(Ordering::Acquire) + WIRE > journal.live_limit {
            return Err(Refusal::Lagged);
        }
        Reservation::take(&observer.live, WIRE, journal.live_limit)
    }

    pub(crate) fn next(&mut self) -> Result<Option<Delivery>, Refusal> {
        let journal = self.journal.lock().unwrap();
        let mut observer = self.observer.lock().unwrap();
        if let Some(reason) = observer.cancelled {
            return Err(reason);
        }
        let Some(first) = journal.records.front() else { return Ok(None) };
        let offset = observer.next.sequence.checked_sub(first.before.sequence).ok_or(Refusal::ResyncRequired)?;
        let Some(record) = journal.records.get(usize::try_from(offset).map_err(|_| Refusal::ResyncRequired)?) else {
            return Ok(None);
        };
        if observer.next != record.before {
            return Err(Refusal::ResyncRequired);
        }
        let bytes = record._charge.bytes;
        let charge = Reservation::take(&observer.live, bytes, journal.live_limit)?;
        observer.queued -= bytes;
        observer.next = record.after;
        Ok(Some(Delivery { record: Arc::clone(record), _charge: charge, _lease: Arc::clone(&self.lease) }))
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut journal = self.journal.lock().unwrap();
        let mut observer = self.observer.lock().unwrap();
        observer.cancel(Refusal::ResyncRequired);
        observer.queued = 0;
        journal.observers.retain(|entry| !entry.ptr_eq(&Arc::downgrade(&self.observer)));
        if journal.observers.is_empty() {
            journal.invalidate(Refusal::ResyncRequired);
        }
    }
}

pub(crate) struct Sequencer {
    cut: CheckpointCut,
    ended: bool,
    journal: Weak<Mutex<Journal>>,
    requested_history: usize,
}

impl Sequencer {
    pub(crate) fn cut(&self) -> CheckpointCut {
        self.cut
    }

    pub(crate) fn new(incarnation: u64) -> Self {
        Self { cut: CheckpointCut { incarnation, ..CheckpointCut::default() }, ended: false, journal: Weak::new(), requested_history: 0 }
    }

    pub(crate) fn output(&mut self, bytes: &[u8]) {
        if bytes.len() > CHUNK {
            self.invalidate();
            self.ended = true;
            return;
        }
        self.append(bytes.len(), false, || Event::Output(bytes.into()));
    }

    pub(crate) fn control(&mut self, control: TerminalControl) {
        let requested = self.requested_history;
        self.append(0, matches!(control, TerminalControl::Resize(_)), || match control {
            TerminalControl::Resize(size) => Event::Resize(size, PaneTerminal::replica_history_limit(size, requested)),
            _ => Event::Control(control),
        });
    }

    pub(crate) fn history_policy(&mut self, limit: usize, size: Size) {
        self.requested_history = limit;
        self.append(0, false, || Event::HistoryPolicy(PaneTerminal::replica_history_limit(size, limit).unwrap_or(0)));
    }

    pub(crate) fn end(&mut self, drained: bool) {
        self.append(0, false, || Event::End { drained });
        self.ended = true;
    }

    pub(crate) fn new_incarnation() -> Option<u64> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1)).ok()
    }

    pub(crate) fn invalidate(&mut self) {
        self.release_journal();
        if let Some(sequence) = self.cut.sequence.checked_add(1) {
            self.cut.sequence = sequence;
        } else {
            self.ended = true;
        }
    }

    fn release_journal(&mut self) {
        if let Some(journal) = self.journal.upgrade() {
            journal.lock().unwrap().invalidate(Refusal::ResyncRequired);
        }
        self.journal = Weak::new();
    }

    fn append(&mut self, bytes: usize, resize: bool, event: impl FnOnce() -> Event) {
        if self.ended {
            return;
        }
        let advance = || Some(CheckpointCut {
            sequence: self.cut.sequence.checked_add(1)?,
            byte_offset: self.cut.byte_offset.checked_add(bytes as u64)?,
            geometry_epoch: self.cut.geometry_epoch.checked_add(u64::from(resize))?,
            ..self.cut
        });
        let Some(next) = advance() else {
            self.release_journal();
            self.ended = true;
            return;
        };
        let previous = std::mem::replace(&mut self.cut, next);
        if let Some(journal) = self.journal.upgrade() {
            journal.lock().unwrap().append(previous, next, bytes, event);
        }
    }

    pub(crate) fn fresh(&mut self, terminal: &PaneTerminal, admission: &Admission, requested_history: usize) -> Result<(Subscription, Snapshot), Refusal> {
        if self.ended {
            return Err(Refusal::Ended);
        }
        let history_limit = PaneTerminal::replica_history_limit(terminal.replica_size(), requested_history).ok_or(Refusal::Budget)?;
        let slot = Reservation::take(&admission.constructing, 1, 1).map_err(|_| Refusal::Busy)?;
        let subscription = self.subscribe(admission, self.cut, false)?;
        let available = admission.limit.saturating_sub(admission.used.load(Ordering::Acquire));
        let bytes = TerminalCheckpointV1::retained_bytes(terminal, available).ok_or(Refusal::SnapshotTooLarge)?;
        let backing = Reservation::take(&admission.used, bytes, admission.limit)?;
        let observer = subscription.observer.lock().unwrap();
        let wire = Reservation::take(&observer.live, CHUNK, admission.live)?;
        let snapshot = Snapshot {
            checkpoint: TerminalCheckpointV1::observation_at_cut(terminal, self.cut, history_limit),
            history_limit,
            observer: Arc::clone(&subscription.observer),
            _backing: backing,
            _slot: slot,
            _lease: Arc::clone(&subscription.lease),
            _wire: wire,
        };
        drop(observer);
        self.requested_history = requested_history;
        Ok((subscription, snapshot))
    }

    pub(crate) fn resume(&mut self, admission: &Admission, cut: CheckpointCut) -> Result<Subscription, Refusal> {
        self.subscribe(admission, cut, true)
    }

    fn subscribe(&mut self, admission: &Admission, cut: CheckpointCut, resume: bool) -> Result<Subscription, Refusal> {
        if self.ended {
            return Err(Refusal::Ended);
        }
        let slot = Reservation::take(&admission.observers, 1, OBSERVERS)?;
        let wire = Reservation::take(&admission.used, admission.live, admission.limit)?;
        let existing = self.journal.upgrade();
        let (journal, mut state);
        if let Some(current) = existing.as_ref()
            && let current_state = current.lock().unwrap()
            && current_state.valid
        {
            journal = Arc::clone(current);
            state = current_state;
        } else {
            if resume {
                return Err(Refusal::ResyncRequired);
            }
            let metadata = Reservation::take(&admission.used, size_of::<Journal>() + OBSERVERS * size_of::<Weak<Mutex<Observer>>>(), admission.limit)?;
            journal = Arc::new(Mutex::new(Journal {
                records: VecDeque::new(),
                observers: Vec::with_capacity(OBSERVERS),
                bytes: 0,
                valid: true,
                limit: admission.journal,
                live_limit: admission.live,
                aggregate: Arc::clone(&admission.used),
                aggregate_limit: admission.limit,
                _metadata: metadata,
            }));
            self.journal = Arc::downgrade(&journal);
            state = journal.lock().unwrap();
        }
        let queued = if cut == self.cut {
            0
        } else {
            let mut records = state.records.iter().skip_while(|record| record.before != cut).peekable();
            if records.peek().is_none() {
                return Err(Refusal::ResyncRequired);
            }
            records.map(|record| record._charge.bytes).sum()
        };
        if queued > admission.live {
            return Err(Refusal::Lagged);
        }
        let observer = Arc::new(Mutex::new(Observer {
            next: cut,
            queued,
            live: Arc::new(AtomicUsize::new(0)),
            cancelled: None,
            wake: None,
        }));
        state.observers.push(Arc::downgrade(&observer));
        drop(state);
        Ok(Subscription { journal, observer, lease: Arc::new(ObserverLease { _wire: wire, _slot: slot }) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_and_suffix_preserve_continuation_while_delivery_is_blocked() {
        let admission = Admission::default();
        let mut stream = Sequencer::new(7);
        let mut terminal = PaneTerminal::new(Size::new(120, 40), 10_000);
        for _ in 0..10_040 {
            terminal.feed(b"A row long enough to make more than one checkpoint chunk.\r\n");
        }
        stream.output(b"\x1b[31");
        terminal.feed(b"\x1b[31");
        let (mut subscription, snapshot) = stream.fresh(&terminal, &admission, 10_000).unwrap();
        assert!(matches!(stream.fresh(&terminal, &admission, 10_000), Err(Refusal::Busy)));
        let entered = std::sync::Barrier::new(2);
        let proceed = std::sync::Barrier::new(2);
        let encoded = std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                let mut result = Vec::new();
                snapshot.encode(|chunk| {
                    if result.is_empty() {
                        entered.wait();
                        proceed.wait();
                    }
                    assert!(chunk.len() <= CHUNK);
                    result.extend_from_slice(chunk);
                    true
                }).unwrap();
                result
            });
            entered.wait();
            stream.output(b"mR");
            terminal.feed(b"mR");
            let mut unrelated = Sequencer::new(8);
            unrelated.output(b"unrelated");
            assert_eq!(unrelated.cut.byte_offset, 9);
            for control in [
                TerminalControl::Resize(Size::new(80, 23)),
                TerminalControl::ClearHistory,
                TerminalControl::Reset,
            ] {
                terminal.apply_control(control);
                stream.control(control);
            }
            stream.history_policy(0, terminal.replica_size());
            stream.output(b"last");
            terminal.feed(b"last");
            stream.end(true);
            proceed.wait();
            writer.join().unwrap()
        });
        let checkpoint = TerminalCheckpointV1::decode(&encoded).unwrap();
        assert_eq!(checkpoint.cut(), CheckpointCut { incarnation: 7, sequence: 1, byte_offset: 4, geometry_epoch: 0 });
        let mut replica = checkpoint.into_terminal();
        let mut count = 0;
        while let Some(delivery) = subscription.next().unwrap() {
            count += 1;
            assert_eq!(delivery.cut().sequence, count + 1);
            match delivery.event() {
                Event::Output(bytes) => replica.feed(bytes),
                Event::Control(control) => replica.apply_control(*control),
                Event::Resize(size, Some(limit)) => {
                    replica.apply_control(TerminalControl::Resize(*size));
                    replica.limit_replica_history(*limit);
                }
                Event::Resize(_, None) => panic!("unexpected oversized resize"),
                Event::HistoryPolicy(limit) => {
                    assert_eq!(*limit, 0);
                    replica.limit_replica_history(*limit);
                }
                Event::End { drained } => assert!(*drained),
            }
        }
        assert_eq!(count, 7);
        assert_eq!(stream.cut.geometry_epoch, 1);
        assert_eq!(stream.cut.byte_offset, 10);
        terminal.limit_replica_history(0);
        assert_eq!(
            TerminalCheckpointV1::after_effects(&terminal).encode(),
            TerminalCheckpointV1::after_effects(&replica).encode(),
        );
        drop(subscription);
        assert_eq!(admission.used.load(Ordering::Acquire), 0);
    }

    #[test]
    fn eviction_and_cancellation_keep_pinned_allocations_charged() {
        let admission = Admission { journal: 400, live: CHUNK + 1024, ..Admission::default() };
        let mut stream = Sequencer::new(1);
        let terminal = PaneTerminal::new(Size::new(8, 2), 0);
        let cut = stream.cut;
        let (mut fast, snapshot) = stream.fresh(&terminal, &admission, 0).unwrap();
        let mut slow = stream.resume(&admission, cut).unwrap();
        stream.output(&[0; 128]);
        let pinned = fast.next().unwrap().unwrap();
        stream.output(&[1; 128]);
        assert!(matches!(slow.next(), Err(Refusal::Lagged)));
        assert!(matches!(stream.resume(&admission, cut), Err(Refusal::ResyncRequired)));
        assert_eq!(fast.next().unwrap().unwrap().event(), &Event::Output(Box::new([1; 128])));
        drop(slow);
        drop(fast);
        assert!(matches!(stream.resume(&admission, stream.cut), Err(Refusal::ResyncRequired)));
        assert!(admission.used.load(Ordering::Acquire) > CHUNK);
        assert_eq!(snapshot.encode(|_| panic!("cancelled snapshot delivered")), Err(Refusal::ResyncRequired));
        assert!(admission.used.load(Ordering::Acquire) > CHUNK);
        drop(pinned);
        assert_eq!(admission.used.load(Ordering::Acquire), 0);
    }

    #[test]
    fn admission_refuses_valid_oversized_terminal_without_touching_it() {
        let admission = Admission { limit: 25_000, live: CHUNK, ..Admission::default() };
        let mut stream = Sequencer::new(1);
        let mut terminal = PaneTerminal::new(Size::new(120, 40), 10_000);
        assert!(matches!(stream.fresh(&terminal, &admission, 10_000), Err(Refusal::SnapshotTooLarge)));
        assert_eq!(admission.used.load(Ordering::Acquire), 0);
        assert_eq!(admission.constructing.load(Ordering::Acquire), 0);
        stream.output(b"still live");
        terminal.feed(b"still live");
        assert_eq!(terminal.parser.screen().contents(), "still live");
        assert_eq!(stream.cut.byte_offset, 10);
    }

    #[test]
    fn cancellation_while_final_checkpoint_chunk_is_in_flight() {
        let admission = Admission::default();
        let mut stream = Sequencer::new(1);
        let terminal = PaneTerminal::new(Size::new(8, 2), 0);
        let (subscriber, snapshot) = stream.fresh(&terminal, &admission, 0).unwrap();
        let mut subscriber = Some(subscriber);
        assert_eq!(
            snapshot.encode(move |chunk| {
                assert!(chunk.len() < CHUNK);
                drop(subscriber.take());
                true
            }),
            Err(Refusal::ResyncRequired),
        );
        assert_eq!(admission.used.load(Ordering::Acquire), 0);
    }
}
