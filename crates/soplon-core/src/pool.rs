//! A small work-sharing pool for walking trees on several threads.
//!
//! Each thread walks depth first on its own; when it meets a subtree and the
//! shared queue is running low it hands the subtree over instead, so idle
//! threads always have something to take. The walk ends when the queue is
//! empty and no thread is busy.

use std::sync::{Condvar, Mutex};

pub struct Queue<T> {
    state: Mutex<State<T>>,
    wake: Condvar,
    /// The queue accepts work only while shorter than this.
    want: usize,
}

struct State<T> {
    tasks: Vec<T>,
    busy: usize,
}

impl<T> Queue<T> {
    /// Hands `task` to the queue if it wants more work; gives it back if not.
    pub fn offer(&self, task: T) -> Result<(), T> {
        let mut s = self.state.lock().expect("queue lock");
        if s.tasks.len() >= self.want {
            return Err(task);
        }
        s.tasks.push(task);
        drop(s);
        self.wake.notify_one();
        Ok(())
    }

    fn next(&self) -> Option<T> {
        let mut s = self.state.lock().expect("queue lock");
        loop {
            if let Some(t) = s.tasks.pop() {
                s.busy += 1;
                return Some(t);
            }
            if s.busy == 0 {
                drop(s);
                self.wake.notify_all();
                return None;
            }
            s = self.wake.wait(s).expect("queue lock");
        }
    }

    fn done(&self) {
        let mut s = self.state.lock().expect("queue lock");
        s.busy -= 1;
        let finished = s.busy == 0 && s.tasks.is_empty();
        drop(s);
        if finished {
            self.wake.notify_all();
        }
    }
}

/// Runs `work` on every seed, and on whatever it offers back to the queue,
/// over `threads` threads. Each thread keeps its own accumulator, made by
/// `init`; they are
/// returned in no particular order.
pub fn run<T, A, I, F>(seeds: Vec<T>, threads: usize, init: I, work: F) -> Vec<A>
where
    T: Send,
    A: Send,
    I: Fn() -> A + Sync,
    F: Fn(T, &Queue<T>, &mut A) + Sync,
{
    let q = Queue {
        state: Mutex::new(State {
            tasks: seeds,
            busy: 0,
        }),
        wake: Condvar::new(),
        want: threads * 2,
    };
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                std::thread::Builder::new()
                    .stack_size(16 << 20)
                    .spawn_scoped(s, || {
                        let mut acc = init();
                        while let Some(t) = q.next() {
                            work(t, &q, &mut acc);
                            q.done();
                        }
                        acc
                    })
                    .expect("a thread can be started")
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("worker"))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Walks a binary tree of the given depth; every node must be seen once.
    #[test]
    fn every_task_runs_exactly_once() {
        let depth = 14u32;
        let counts = run(
            vec![0u32],
            8,
            || 0u64,
            |level, q, acc: &mut u64| {
                let mut stack = vec![level];
                while let Some(l) = stack.pop() {
                    *acc += 1;
                    if l < depth {
                        for _ in 0..2 {
                            if let Err(t) = q.offer(l + 1) {
                                stack.push(t);
                            }
                        }
                    }
                }
            },
        );
        assert_eq!(counts.iter().sum::<u64>(), (1u64 << (depth + 1)) - 1);
    }

    #[test]
    fn no_seeds_means_no_work() {
        let out = run(
            Vec::<u8>::new(),
            4,
            || 0u32,
            |_, _, acc: &mut u32| *acc += 1,
        );
        assert_eq!(out.iter().sum::<u32>(), 0);
    }
}
