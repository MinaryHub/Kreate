//! Things made beside the window's own work: a shader built, a picture put on
//! the device, on a thread of its own while the frames go on.
//!
//! Two pieces. A [`Slot`] is a thing being made, that whoever holds it can ask
//! after or wait for; a [`Lane`] is the few threads that make such things in
//! turn. What a caller does until its thing is there — show something simpler,
//! or wait — is the caller's.
//!
//! And for who has to wait for all of them, [`side_by_side`].

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

/// Locks, whoever panicked with the lock held: nothing here is ever left half
/// written.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What has come of a thing being made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Made<T> {
    NotYet,
    Ready(T),
    Failed(String),
}

/// A thing being made, once, for everyone who holds this.
pub(crate) struct Slot<T> {
    state: Mutex<Made<T>>,
    done: Condvar,
}

impl<T: Clone> Slot<T> {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(Made::NotYet),
            done: Condvar::new(),
        }
    }

    /// How it stands now.
    pub fn now(&self) -> Made<T> {
        lock(&self.state).clone()
    }

    /// It, if it is there.
    pub fn ready(&self) -> Option<T> {
        match &*lock(&self.state) {
            Made::Ready(it) => Some(it.clone()),
            _ => None,
        }
    }

    /// Whether it is neither there nor given up.
    pub fn making(&self) -> bool {
        matches!(*lock(&self.state), Made::NotYet)
    }

    pub fn failed(&self) -> bool {
        matches!(*lock(&self.state), Made::Failed(_))
    }

    /// What comes of it in the end.
    pub fn wait(&self) -> Made<T> {
        let mut state = lock(&self.state);
        while matches!(*state, Made::NotYet) {
            state = self
                .done
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        state.clone()
    }

    pub fn finish(&self, made: Result<T, String>) {
        *lock(&self.state) = match made {
            Ok(it) => Made::Ready(it),
            Err(why) => Made::Failed(why),
        };
        self.done.notify_all();
    }
}

type Job = Box<dyn FnOnce() + Send>;

/// A few threads that take jobs in the order they come, and end when there is
/// nothing left to do.
pub(crate) struct Lane {
    name: &'static str,
    at_once: usize,
    /// What waits for a thread, and how many there are.
    jobs: Mutex<(VecDeque<Job>, usize)>,
}

impl Lane {
    pub const fn new(name: &'static str, at_once: usize) -> Self {
        Self {
            name,
            at_once,
            jobs: Mutex::new((VecDeque::new(), 0)),
        }
    }

    /// Has `job` done on one of the threads. One that panics takes nobody
    /// with it: who waits for it is told by its own means ([`run_for`]).
    pub fn put(&'static self, job: impl FnOnce() + Send + 'static) {
        {
            let mut jobs = lock(&self.jobs);
            jobs.0.push_back(Box::new(job));
            if jobs.1 >= self.at_once {
                return;
            }
            jobs.1 += 1;
        }
        let work = || loop {
            let job = {
                let mut jobs = lock(&self.jobs);
                match jobs.0.pop_front() {
                    Some(job) => job,
                    None => {
                        jobs.1 -= 1;
                        return;
                    }
                }
            };
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
        };
        // A shader compiler walks deep trees: more stack than a thread is
        // given.
        let started = std::thread::Builder::new()
            .name(self.name.into())
            .stack_size(16 << 20)
            .spawn(work);
        if started.is_err() {
            // No thread to be had: then here, and the caller waits.
            work();
        }
    }
}

/// Calls the closures of these names side by side, each on a thread of its
/// own, and has what each one makes take the place of its name.
///
/// For what is made of many shaders. Compiling one is work for the processor,
/// and none waits for another: the devices are made to be asked by several
/// threads at once.
macro_rules! side_by_side {
    ($($it:ident),+ $(,)?) => {
        let ($($it,)+) = std::thread::scope(|scope| {
            $(let $it = scope.spawn($it);)+
            ($($it.join().unwrap_or_else(|why| std::panic::resume_unwind(why)),)+)
        });
    };
}
pub(crate) use side_by_side;

/// Makes what `slot` is for, and says so however it ends.
pub(crate) fn run_for<T: Clone>(slot: &Slot<T>, make: impl FnOnce() -> Result<T, String>) {
    slot.finish(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(make))
            .unwrap_or_else(|_| Err("making it stopped half way".into())),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// What is made side by side is there under the names it was asked by, and
    /// what goes wrong in one goes wrong for who asked.
    #[test]
    fn things_made_side_by_side_come_back_by_name() {
        let given = [3usize, 5];
        let started = std::sync::Barrier::new(2);
        let sum = || {
            // Nobody gets past here alone: the two are under way at once.
            started.wait();
            given.iter().sum::<usize>()
        };
        let words = || {
            started.wait();
            format!("{} and {}", given[0], given[1])
        };
        side_by_side!(sum, words);
        assert_eq!((sum, words.as_str()), (8, "3 and 5"));

        let wrong = std::panic::catch_unwind(|| {
            let fine = || 1;
            let broken = || -> usize { panic!("this one goes wrong on purpose") };
            side_by_side!(fine, broken);
            fine + broken
        });
        assert!(wrong.is_err());
    }

    /// Everything put in a lane is done, by no more threads than it has, and
    /// a job that panics takes neither the lane nor its waiter with it.
    #[test]
    fn a_lane_does_every_job_whatever_becomes_of_one() {
        static LANE: Lane = Lane::new("test lane", 2);
        static AT_WORK: Mutex<(usize, usize)> = Mutex::new((0, 0));
        let slots: Vec<Arc<Slot<usize>>> = (0..20).map(|_| Arc::new(Slot::new())).collect();
        for (i, slot) in slots.iter().enumerate() {
            let slot = slot.clone();
            LANE.put(move || {
                {
                    let mut at = lock(&AT_WORK);
                    at.0 += 1;
                    at.1 = at.1.max(at.0);
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
                run_for(&slot, || {
                    assert!(i != 7, "this one goes wrong on purpose");
                    Ok(i * i)
                });
                lock(&AT_WORK).0 -= 1;
            });
        }
        for (i, slot) in slots.iter().enumerate() {
            match slot.wait() {
                Made::Ready(n) => assert_eq!(n, i * i),
                Made::Failed(_) => assert_eq!(i, 7),
                Made::NotYet => unreachable!("waited for"),
            }
            assert!(!slot.making());
            assert_eq!(slot.failed(), i == 7);
            assert_eq!(slot.ready().is_some(), i != 7);
        }
        assert!(lock(&AT_WORK).1 <= 2);
        // And it takes work again after it had run dry.
        let slot = Arc::new(Slot::new());
        let its = slot.clone();
        LANE.put(move || run_for(&its, || Ok(1)));
        assert_eq!(slot.wait(), Made::Ready(1));
    }
}
