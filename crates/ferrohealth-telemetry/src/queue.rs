// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's writer thread.
//!
//! Every line an event renders is handed over a bounded channel to one
//! thread that writes the target, so the emitting thread never takes the
//! target's lock or makes the write. The thread joins every line queued when
//! it wakes into one write, so a busy server makes one system call for many
//! lines where it made one a line. A full channel holds the emitter back
//! until there is room: no line is dropped, audit lines included.
//! [`Queue::close`] writes every queued line, in order, and every later line
//! is written on the emitting thread. No specification governs this: our own
//! design.

use std::io::{self, Write};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::thread::{self, JoinHandle};

use tracing_subscriber::fmt::MakeWriter;

/// The lines the channel holds before an emitter waits for room.
const CAPACITY: usize = 16_384;

/// The bytes of queued lines the writer thread joins into one write; a
/// longer line is written whole on its own.
const BATCH: usize = 64 * 1024;

/// The writer thread of one target, and the channel to it.
pub(crate) struct Queue<T> {
    sender: RwLock<Option<SyncSender<Vec<u8>>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    target: Arc<Mutex<T>>,
}

impl<T> std::fmt::Debug for Queue<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let open = self
            .sender
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some();
        f.debug_struct("Queue")
            .field("open", &open)
            .finish_non_exhaustive()
    }
}

impl<T> Queue<T>
where
    T: Write + Send + 'static,
{
    /// Starts the writer thread of `target`.
    ///
    /// # Errors
    ///
    /// Returns the I/O error of a thread the system cannot start.
    pub(crate) fn start(target: T) -> io::Result<Arc<Self>> {
        let target = Arc::new(Mutex::new(target));
        let (sender, receiver) = mpsc::sync_channel(CAPACITY);
        let written = Arc::clone(&target);
        let worker = thread::Builder::new()
            .name(String::from("ferrohealth-console"))
            .spawn(move || drain(&receiver, &written))?;
        Ok(Arc::new(Self {
            sender: RwLock::new(Some(sender)),
            worker: Mutex::new(Some(worker)),
            target,
        }))
    }

    /// Hands `line` to the writer thread, waiting while the channel is full,
    /// or writes it here once the queue is closed.
    fn push(&self, line: Vec<u8>) {
        if line.is_empty() {
            return;
        }
        let line = {
            let sender = self.sender.read().unwrap_or_else(PoisonError::into_inner);
            match sender.as_ref() {
                Some(sender) => match sender.send(line) {
                    Ok(()) => return,
                    Err(mpsc::SendError(line)) => line,
                },
                None => line,
            }
        };
        let mut target = self.target.lock().unwrap_or_else(PoisonError::into_inner);
        let _written = target.write_all(&line).and_then(|()| target.flush());
    }

    /// Writes every queued line, in order, stops the writer thread, and has
    /// every later line written on the thread that emits it.
    pub(crate) fn close(&self) {
        let closed = self
            .sender
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(closed);
        let worker = self
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(worker) = worker {
            let _joined = worker.join();
        }
    }
}

/// A queue of any target, as the telemetry that closes it holds it.
pub(crate) trait Close: Send + Sync {
    /// Writes every queued line, in order, and stops the writer thread.
    fn close(&self);
}

impl<T> Close for Queue<T>
where
    T: Write + Send + 'static,
{
    fn close(&self) {
        Queue::close(self);
    }
}

/// Writes each line `receiver` hands over to `target`, every line queued at
/// that moment in one write of at most [`BATCH`] bytes, flushing whenever the
/// channel runs empty, until every sender is gone and the channel is drained.
fn drain<T: Write>(receiver: &Receiver<Vec<u8>>, target: &Mutex<T>) {
    let mut batch = Vec::with_capacity(BATCH);
    while let Ok(first) = receiver.recv() {
        let mut target = target.lock().unwrap_or_else(PoisonError::into_inner);
        batch.extend_from_slice(&first);
        while let Ok(next) = receiver.try_recv() {
            if batch.len() + next.len() > BATCH {
                let _written = target.write_all(&batch);
                batch.clear();
            }
            batch.extend_from_slice(&next);
        }
        let _written = target.write_all(&batch);
        batch.clear();
        if batch.capacity() > BATCH {
            batch.shrink_to(BATCH);
        }
        let _flushed = target.flush();
    }
}

/// The [`MakeWriter`] of a [`Queue`]: each writer collects one record and
/// hands it to the queue when dropped.
pub(crate) struct QueueWriter<T>(pub(crate) Arc<Queue<T>>);

impl<'a, T> MakeWriter<'a> for QueueWriter<T>
where
    T: Write + Send + 'static,
{
    type Writer = Line<'a, T>;

    fn make_writer(&'a self) -> Self::Writer {
        Line {
            queue: &self.0,
            buffer: Vec::new(),
        }
    }
}

/// One record on its way to a [`Queue`].
pub(crate) struct Line<'a, T>
where
    T: Write + Send + 'static,
{
    queue: &'a Queue<T>,
    buffer: Vec<u8>,
}

impl<T> Write for Line<'_, T>
where
    T: Write + Send + 'static,
{
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<T> Drop for Line<'_, T>
where
    T: Write + Send + 'static,
{
    fn drop(&mut self) {
        self.queue.push(std::mem::take(&mut self.buffer));
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::sync::{Arc, Mutex};

    use tracing_subscriber::fmt::MakeWriter as _;

    use super::{Queue, QueueWriter};

    /// A target the test reads back.
    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Shared {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .expect("the target lock")
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn lines(shared: &Shared) -> Vec<String> {
        String::from_utf8(shared.0.lock().expect("the target lock").clone())
            .expect("UTF-8")
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn every_line_written_before_close_reaches_the_target_in_order() {
        let shared = Shared::default();
        let writer = QueueWriter(Queue::start(shared.clone()).expect("the thread starts"));
        for i in 0..50_000 {
            writeln!(writer.make_writer(), "line {i}").expect("a write");
        }
        writer.0.close();
        let written = lines(&shared);
        assert_eq!(
            50_000,
            written.len(),
            "no line is lost, though the channel filled"
        );
        assert!(
            written
                .iter()
                .enumerate()
                .all(|(i, line)| *line == format!("line {i}")),
            "the lines keep their order"
        );
    }

    #[test]
    fn lines_from_many_threads_all_arrive_whole() {
        let shared = Shared::default();
        let writer = Arc::new(QueueWriter(
            Queue::start(shared.clone()).expect("the thread starts"),
        ));
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let writer = Arc::clone(&writer);
                std::thread::spawn(move || {
                    for i in 0..5_000 {
                        writeln!(writer.make_writer(), "thread {t} line {i}").expect("a write");
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().expect("the thread ends");
        }
        writer.0.close();
        let written = lines(&shared);
        assert_eq!(40_000, written.len(), "every line arrives");
        assert!(
            written.iter().all(|line| line.starts_with("thread ")),
            "no line is torn"
        );
    }

    /// A target whose writes wait until the test opens it.
    #[derive(Clone)]
    struct Gated {
        shared: Shared,
        open: Arc<(Mutex<bool>, std::sync::Condvar)>,
    }

    impl std::io::Write for Gated {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let (open, opened) = &*self.open;
            let mut is_open = open.lock().expect("the gate lock");
            while !*is_open {
                is_open = opened.wait(is_open).expect("the gate lock");
            }
            drop(is_open);
            self.shared.write(buf)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn close_waits_until_every_queued_line_is_written() {
        let shared = Shared::default();
        let open = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let gated = Gated {
            shared: shared.clone(),
            open: Arc::clone(&open),
        };
        let writer = QueueWriter(Queue::start(gated).expect("the thread starts"));
        for i in 0..1_000 {
            writeln!(writer.make_writer(), "queued {i}").expect("a write");
        }
        assert!(lines(&shared).is_empty(), "the lines wait in the queue");
        let opener = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let (is_open, opened) = &*open;
            *is_open.lock().expect("the gate lock") = true;
            opened.notify_all();
        });
        writer.0.close();
        assert_eq!(
            1_000,
            lines(&shared).len(),
            "close returns once every line is written"
        );
        opener.join().expect("the opener ends");
    }

    /// A gated target that counts the writes it is given.
    #[derive(Clone)]
    struct Counted {
        gated: Gated,
        calls: Arc<Mutex<usize>>,
    }

    impl std::io::Write for Counted {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            *self.calls.lock().expect("the count lock") += 1;
            self.gated.write(buf)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_lines_queued_while_the_target_is_busy_reach_it_in_one_write_each_batch() {
        let shared = Shared::default();
        let open = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let calls = Arc::new(Mutex::new(0));
        let counted = Counted {
            gated: Gated {
                shared: shared.clone(),
                open: Arc::clone(&open),
            },
            calls: Arc::clone(&calls),
        };
        let writer = QueueWriter(Queue::start(counted).expect("the thread starts"));
        for i in 0..2_000 {
            writeln!(writer.make_writer(), "queued {i:04}").expect("a write");
        }
        {
            let (is_open, opened) = &*open;
            *is_open.lock().expect("the gate lock") = true;
            opened.notify_all();
        }
        writer.0.close();
        let written = lines(&shared);
        assert_eq!(2_000, written.len(), "every line arrives");
        assert!(
            written
                .iter()
                .enumerate()
                .all(|(i, line)| *line == format!("queued {i:04}")),
            "the lines keep their order"
        );
        // Each line is 12 bytes, so the 2,000 need one write for the line the
        // thread woke on and one for each 64 KiB of the rest.
        let count = *calls.lock().expect("the count lock");
        assert!(count <= 3, "{count} writes for 2,000 lines");
    }

    #[test]
    fn a_line_after_close_is_written_on_the_emitting_thread() {
        let shared = Shared::default();
        let writer = QueueWriter(Queue::start(shared.clone()).expect("the thread starts"));
        writeln!(writer.make_writer(), "before").expect("a write");
        writer.0.close();
        writeln!(writer.make_writer(), "after").expect("a write");
        writer.0.close();
        assert_eq!(vec!["before", "after"], lines(&shared));
    }
}
