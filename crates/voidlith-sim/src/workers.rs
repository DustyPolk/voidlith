//! Threads for the stages of the simulation that can use more than one (SPEC.md section 13.3):
//! a few helpers, started once, that sleep until a stage has work for them.
//!
//! A stage hands over a slice and a function with `Workers::each_mut`. The function is called
//! once for every element, by the calling thread and by as many helpers as the work is for,
//! and each call may write its own element and nothing else. So the result is the same
//! whatever the number of threads, and the same on a machine that has none to spare: the web
//! build has no helpers and does every element on the calling thread.
//!
//! Nothing here allocates once the helpers are started, and a stage with little to do wakes
//! nobody. One job runs at a time: a second caller that finds the helpers busy does its work
//! alone and waits for no one.

use std::any::Any;
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::JoinHandle;

/// The most threads a stage uses unless `set_threads` says otherwise. The heat step's worst
/// case gains under 3% from more.
pub const DEFAULT_MAX_THREADS: usize = 8;

/// How many elements a thread takes at a time: enough that threads working through quick
/// elements seldom meet at the counter, few enough that a helper that wakes late still finds
/// some left. From 1 to 16 the heat step takes the same time.
#[cfg(feature = "sim-world")]
const BATCH: usize = 4;

/// Sets how many threads a stage of the simulation may use, the calling thread among them:
/// 1 for none but the caller's, 0 for the default (as many as the machine has, at most
/// `DEFAULT_MAX_THREADS`). For the whole process. The world comes out the same whatever the
/// number. Raising it starts threads at the call, which allocates; nothing is started in a
/// tick. On the web build it is always 1.
pub fn set_threads(threads: usize) {
    shared().resize(if threads == 0 { default_threads() } else { threads });
}

/// How many threads a stage may use now, the calling thread among them.
pub fn threads() -> usize {
    shared().most.load(Ordering::Relaxed)
}

/// How many elements threads other than the caller's have worked on since the process began:
/// for tests and benchmarks, to show that work did go to them.
#[doc(hidden)]
pub fn helper_items() -> u64 {
    shared().helper_items()
}

#[doc(hidden)]
pub fn each_seat<T: Send, F: Fn(usize, &mut T) + Sync>(seats: &mut [T], f: F) {
    let (per_thread, batch) = (1, 1);
    shared().run(seats, per_thread, batch, f)
}

#[doc(hidden)]
pub fn start_helpers() {
    shared();
}

fn default_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(DEFAULT_MAX_THREADS)
}

/// The process's workers, started on the first call.
pub(crate) fn shared() -> &'static Workers {
    static SHARED: OnceLock<Workers> = OnceLock::new();
    SHARED.get_or_init(|| Workers::new(default_threads() - 1))
}

/// How many threads to use for `items` elements when each thread should have `per_thread` of
/// them and `most` threads may be used: one until there is work for two.
fn threads_for(items: usize, per_thread: usize, most: usize) -> usize {
    (items / per_thread.max(1)).clamp(1, most.max(1))
}

/// Threads that sleep until a stage has work for them.
pub(crate) struct Workers {
    shared: Arc<Shared>,
    busy: AtomicBool,
    /// The most threads a job uses, the caller's among them.
    most: AtomicUsize,
    helpers: Mutex<Vec<JoinHandle<()>>>,
}

struct Shared {
    state: Mutex<State>,
    /// Tells sleeping helpers that a job has a seat for them, or that they are to end.
    wake: Condvar,
    /// Tells the caller that the last helper has left its job.
    done: Condvar,
    helper_items: AtomicU64,
}

struct State {
    /// The job helpers may join, while one is posted.
    job: Option<Job>,
    /// How many more helpers the job has work for.
    seats: usize,
    /// How many helpers are in the job now.
    inside: usize,
    quit: bool,
    /// What a helper's call of the job's function panicked with, for the caller to raise.
    panic: Option<Box<dyn Any + Send>>,
}

/// A `Task` with its types forgotten, so that helpers started long before can run it.
#[derive(Clone, Copy)]
struct Job {
    run: unsafe fn(*const ()) -> usize,
    task: *const (),
}

// SAFETY: `task` points at a `Task<T, F>` with `T: Send` and `F: Sync`, which is all that
// `run` touches through it, from any thread.
unsafe impl Send for Job {}

struct Task<'a, T, F> {
    items: *mut T,
    len: usize,
    /// The first element no thread has taken.
    next: AtomicUsize,
    batch: usize,
    f: &'a F,
    _items: PhantomData<&'a mut [T]>,
}

impl<T: Send, F: Fn(usize, &mut T) + Sync> Task<'_, T, F> {
    /// Takes elements until none are left, and says how many it took. Every thread in the
    /// job runs this.
    fn work(&self) -> usize {
        let mut taken = 0;
        loop {
            let start = self.next.fetch_add(self.batch, Ordering::Relaxed);
            if start >= self.len {
                return taken;
            }
            let end = (start + self.batch).min(self.len);
            for i in start..end {
                // SAFETY: `fetch_add` gives each range to one thread, `i < len`, and `run`
                // holds the only borrow of the slice until every thread has left the job.
                (self.f)(i, unsafe { &mut *self.items.add(i) });
            }
            taken += end - start;
        }
    }

    /// `work` for a helper, which knows the task only as a pointer.
    ///
    /// SAFETY: `task` must point at a `Task<T, F>` of these very types that outlives the call.
    unsafe fn run(task: *const ()) -> usize {
        unsafe { &*task.cast::<Self>() }.work()
    }
}

/// A posted job. Dropping it takes the job down and waits until every helper that joined
/// has left, so that what the job borrows can end.
struct Posted<'a> {
    shared: &'a Shared,
}

impl Drop for Posted<'_> {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        (state.job, state.seats) = (None, 0);
        while state.inside > 0 {
            state = self.shared.done.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// The helpers' busy flag, held: put down again when dropped.
struct Busy<'a>(&'a AtomicBool);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Offers `task` to `seats` helpers. The task stays borrowed until the `Posted` that comes
    /// back is dropped, and by then no helper is in it.
    fn post<'a, T: Send, F: Fn(usize, &mut T) + Sync>(&'a self, task: &'a Task<'_, T, F>, seats: usize) -> Posted<'a> {
        let mut state = self.lock();
        state.job = Some(Job { run: Task::<T, F>::run, task: (task as *const Task<'_, T, F>).cast() });
        (state.seats, state.panic) = (seats, None);
        drop(state);
        for _ in 0..seats {
            self.wake.notify_one();
        }
        Posted { shared: self }
    }

    /// What a helper thread does until it is told to end: sleep, join a job, leave it.
    fn help(&self) {
        let mut state = self.lock();
        loop {
            while state.seats == 0 {
                if state.quit {
                    return;
                }
                state = self.wake.wait(state).unwrap_or_else(PoisonError::into_inner);
            }
            let job = state.job.expect("a seat is offered only while a job is posted");
            state.seats -= 1;
            state.inside += 1;
            drop(state);
            // SAFETY: the job was posted when this helper joined it, under the lock, and the
            // `Posted` that holds its task cannot be dropped while `inside` counts this helper.
            let took = catch_unwind(AssertUnwindSafe(|| unsafe { (job.run)(job.task) }));
            state = self.lock();
            // A second panic of the job is dropped once the lock is let go and the caller no
            // longer waits for this helper, so that its `Drop` cannot leave the caller waiting.
            let mut spare = None;
            match took {
                Ok(took) => _ = self.helper_items.fetch_add(took as u64, Ordering::Relaxed),
                Err(panic) if state.panic.is_none() => state.panic = Some(panic),
                Err(panic) => spare = Some(panic),
            }
            state.inside -= 1;
            if state.inside == 0 {
                self.done.notify_one();
            }
            if spare.is_some() {
                drop(state);
                drop(spare);
                state = self.lock();
            }
        }
    }
}

impl Workers {
    /// Starts `helpers` threads, fewer if the system refuses, none on the web build.
    pub(crate) fn new(helpers: usize) -> Workers {
        let state = State { job: None, seats: 0, inside: 0, quit: false, panic: None };
        let shared = Arc::new(Shared { state: Mutex::new(state), wake: Condvar::new(), done: Condvar::new(), helper_items: AtomicU64::new(0) });
        let workers = Workers { shared, busy: AtomicBool::new(false), most: AtomicUsize::new(1), helpers: Mutex::new(Vec::new()) };
        workers.resize(helpers + 1);
        workers
    }

    /// Lets a job use `threads` threads, the caller's among them, starting the helpers that
    /// are missing. Helpers no longer wanted stay asleep.
    fn resize(&self, threads: usize) {
        let mut helpers = self.helpers.lock().unwrap_or_else(PoisonError::into_inner);
        while helpers.len() + 1 < threads && !cfg!(target_family = "wasm") {
            let shared = self.shared.clone();
            match std::thread::Builder::new().name("voidlith sim".into()).spawn(move || shared.help()) {
                Ok(helper) => helpers.push(helper),
                Err(_) => break,
            }
        }
        self.most.store(threads.clamp(1, helpers.len() + 1), Ordering::Relaxed);
    }

    /// How many elements this pool's helpers have worked on.
    pub(crate) fn helper_items(&self) -> u64 {
        self.shared.helper_items.load(Ordering::Relaxed)
    }

    /// Calls `f(i, &mut items[i])` once for every `i`, on this thread and on as many helpers as
    /// there are `per_thread` items for, and returns when every call has returned. Which thread
    /// takes which item is not fixed, so `f` must give the same result whoever runs it. With
    /// fewer than `2 * per_thread` items, with no helpers, or while another call is using this
    /// pool (one from inside `f` included), every item is done on this thread and no thread is
    /// woken. Allocates nothing. A panic in `f` on any thread is raised again here, after
    /// every thread has left `f`.
    #[cfg(feature = "sim-world")]
    pub(crate) fn each_mut<T: Send, F: Fn(usize, &mut T) + Sync>(&self, items: &mut [T], per_thread: usize, f: F) {
        self.run(items, per_thread, BATCH, f)
    }

    fn run<T: Send, F: Fn(usize, &mut T) + Sync>(&self, items: &mut [T], per_thread: usize, batch: usize, f: F) {
        let task = Task { items: items.as_mut_ptr(), len: items.len(), next: AtomicUsize::new(0), batch, f: &f, _items: PhantomData };
        let threads = threads_for(items.len(), per_thread, self.most.load(Ordering::Relaxed));
        if threads < 2 || self.busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            task.work();
            return;
        }
        // Dropped in turn, last first, also when `f` panics here: the job is taken down and
        // its helpers waited for, and only then is the pool free for the next caller.
        let _busy = Busy(&self.busy);
        let posted = self.shared.post(&task, threads - 1);
        task.work();
        drop(posted);
        if let Some(panic) = self.shared.lock().panic.take() {
            resume_unwind(panic);
        }
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.shared.lock().quit = true;
        self.shared.wake.notify_all();
        for helper in self.helpers.get_mut().unwrap_or_else(PoisonError::into_inner).drain(..) {
            let _ = helper.join();
        }
    }
}

#[cfg(all(test, feature = "sim-world"))]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::time::{Duration, Instant};

    const POOLS: [usize; 4] = [0, 1, 3, 7];
    const LENGTHS: [usize; 6] = [0, 1, 2, 63, 64, 1000];

    #[test]
    fn one_thread_until_there_is_work_for_two() {
        for (items, per_thread, most, threads) in [(0, 32, 8, 1), (63, 32, 8, 1), (64, 32, 8, 2), (95, 32, 8, 2), (96, 32, 8, 3), (10_000, 32, 8, 8), (10_000, 32, 1, 1), (10_000, 32, 0, 1), (5, 0, 8, 5), (5, 1, 8, 5), (9, 1, 8, 8)] {
            assert_eq!(threads_for(items, per_thread, most), threads, "{items} items, {per_thread} a thread, at most {most}");
        }
    }

    /// Waits until `flag` is set by another thread, and says whether it was within ten seconds.
    fn set_in_time(flag: &AtomicBool) -> bool {
        let start = Instant::now();
        while !flag.load(Ordering::SeqCst) {
            if start.elapsed() > Duration::from_secs(10) {
                return false;
            }
            std::thread::yield_now();
        }
        true
    }

    /// Runs a job in which the caller's thread and each helper that joins wait, inside `f`,
    /// until a thread of the other kind is inside `f` too, and then call `then`, which is told
    /// whether it is on the caller's thread. Says whether they met: within ten seconds, or not
    /// at all when no helper is free to join.
    fn meet(workers: &Workers, then: impl Fn(bool) + Sync) -> bool {
        let caller = std::thread::current().id();
        let (caller_in, helper_in, alone) = (AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false));
        workers.each_mut(&mut [0u32; 1024], 1, |_, _| {
            let mine = std::thread::current().id() == caller;
            let (here, there) = if mine { (&caller_in, &helper_in) } else { (&helper_in, &caller_in) };
            here.store(true, Ordering::SeqCst);
            if alone.load(Ordering::SeqCst) || !set_in_time(there) {
                alone.store(true, Ordering::SeqCst);
            } else {
                then(mine);
            }
        });
        !alone.load(Ordering::SeqCst)
    }

    #[test]
    fn each_item_is_given_once() {
        for helpers in POOLS {
            let workers = Workers::new(helpers);
            for round in 0..2000 {
                let len = LENGTHS[round % LENGTHS.len()];
                let mut items = vec![0u32; len];
                // An item given twice ends above 1000; one never given stays 0; one given under
                // another's index holds the wrong number.
                workers.each_mut(&mut items, 1, |i, item| *item = *item * 1000 + i as u32 + 1);
                assert!(items.iter().enumerate().all(|(i, &item)| item == i as u32 + 1), "{helpers} helpers, {len} items, round {round}");
            }
            if helpers == 0 {
                assert_eq!(workers.helper_items(), 0);
            } else {
                assert!(meet(&workers, |_| ()), "none of {helpers} helpers joined a job");
            }
        }
    }

    #[test]
    fn a_job_is_over_when_the_call_returns() {
        for helpers in POOLS {
            let workers = Workers::new(helpers);
            let (calls, inside) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let (mut data, mut expected) = ([0u64; 5000], 0);
            for round in 0..10_000u64 {
                // From 2 items, where helpers come after the job is over, to all 5,000.
                let len = if round % 500 == 499 { 5000 } else { 2 + (round as usize * 7) % 70 };
                workers.each_mut(&mut data[..len], 1, |i, value| {
                    inside.fetch_add(1, Ordering::SeqCst);
                    *value = round << 16 | i as u64;
                    calls.fetch_add(1, Ordering::SeqCst);
                    inside.fetch_sub(1, Ordering::SeqCst);
                });
                // No call is still running, none is yet to come, and what they wrote is here.
                expected += len;
                assert_eq!((inside.load(Ordering::SeqCst), calls.load(Ordering::SeqCst)), (0, expected), "{helpers} helpers, round {round}");
                assert!(data[..len].iter().enumerate().all(|(i, &value)| value == round << 16 | i as u64));
                data[..len].fill(u64::MAX);
            }
            assert!(data.iter().all(|&value| value == u64::MAX), "a call wrote after its job was over");
        }
    }

    #[test]
    fn a_panic_reaches_the_caller_and_the_pool_goes_on() {
        let workers = Workers::new(3);
        for round in 0..50 {
            for on_caller in [true, false] {
                let met = catch_unwind(AssertUnwindSafe(|| meet(&workers, |mine| assert!(mine != on_caller, "on purpose"))));
                assert!(met.is_err(), "round {round}: no panic came out, on the caller's thread: {on_caller}, met: {met:?}");
            }
        }
        // The pool is whole: the next job runs every item, and helpers still join.
        let mut items = vec![0u32; 1000];
        workers.each_mut(&mut items, 1, |i, item| *item = i as u32 + 1);
        assert!(items.iter().enumerate().all(|(i, &item)| item == i as u32 + 1));
        assert!(meet(&workers, |_| ()), "no helper joined a job after the panics");
    }

    #[test]
    fn a_panicking_caller_waits_for_its_workers() {
        let workers = Workers::new(3);
        let caller = std::thread::current().id();
        for _ in 0..20 {
            let (caller_in, helper_in, inside, finished) = (AtomicBool::new(false), AtomicBool::new(false), AtomicUsize::new(0), AtomicUsize::new(0));
            let mut items = [0u32; 256];
            let unwound = catch_unwind(AssertUnwindSafe(|| {
                workers.each_mut(&mut items, 1, |_, item| {
                    if std::thread::current().id() == caller {
                        // Panic only once a helper holds an item, which the first keeps a while.
                        caller_in.store(true, Ordering::SeqCst);
                        assert!(set_in_time(&helper_in), "no helper joined the job");
                        panic!("the caller");
                    }
                    inside.fetch_add(1, Ordering::SeqCst);
                    let first = !helper_in.swap(true, Ordering::SeqCst);
                    if set_in_time(&caller_in) && first {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    *item = 1;
                    finished.fetch_add(1, Ordering::SeqCst);
                    inside.fetch_sub(1, Ordering::SeqCst);
                });
            }));
            assert!(unwound.is_err() && helper_in.load(Ordering::SeqCst));
            // The panic did not get out while a helper was still in `f`.
            assert_eq!(inside.load(Ordering::SeqCst), 0, "a helper was still at work when the caller unwound");
            assert_eq!(items.iter().sum::<u32>() as usize, finished.load(Ordering::SeqCst));
            assert!(finished.load(Ordering::SeqCst) > 0);
        }
        // The flag was put down: the next call has helpers again.
        assert!(meet(&workers, |_| ()), "no helper joined a job after the caller's panic");
    }

    #[test]
    fn a_busy_pool_does_the_work_on_the_caller() {
        let workers = Workers::new(3);
        // A call from inside `f`: the pool is busy with the outer job, so the inner one is done
        // where it is called.
        let mut outer = vec![[0u32; 40]; 200];
        workers.each_mut(&mut outer, 1, |i, row| {
            let here = std::thread::current().id();
            workers.each_mut(row, 1, |j, item| {
                assert_eq!(std::thread::current().id(), here, "an inner job left its thread");
                *item = (i * 40 + j) as u32 + 1;
            });
        });
        assert!(outer.iter().flatten().enumerate().all(|(n, &item)| item == n as u32 + 1));

        // Two threads that call at once: both get every item done, whoever has the helpers.
        let barrier = Barrier::new(2);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    barrier.wait();
                    for round in 0..500u32 {
                        let mut items = vec![0u32; 300];
                        workers.each_mut(&mut items, 1, |i, item| *item = *item * 1000 + round + i as u32 + 1);
                        assert!(items.iter().enumerate().all(|(i, &item)| item == round + i as u32 + 1));
                    }
                });
            }
        });
    }

    #[test]
    fn a_seat_a_thread() {
        let workers = Workers::new(3);
        for _ in 0..20 {
            let inside = AtomicUsize::new(0);
            let mut seats = [None; 4];
            workers.run(&mut seats, 1, 1, |_, seat| {
                inside.fetch_add(1, Ordering::SeqCst);
                let start = Instant::now();
                while inside.load(Ordering::SeqCst) < 4 && start.elapsed() < Duration::from_secs(10) {
                    std::thread::yield_now();
                }
                *seat = Some(std::thread::current().id());
            });
            let threads: std::collections::HashSet<_> = seats.iter().flatten().collect();
            assert_eq!(threads.len(), 4, "four seats on {} threads", threads.len());
        }
    }

    #[test]
    fn little_work_wakes_nobody() {
        let workers = Workers::new(3);
        let mut items = vec![0u32; 63];
        for _ in 0..1000 {
            workers.each_mut(&mut items, 32, |_, item| *item += 1);
        }
        assert!(items.iter().all(|&item| item == 1000));
        assert_eq!(workers.helper_items(), 0);
        assert!(meet(&workers, |_| ()), "with work for them, helpers join");
    }

    #[test]
    fn dropping_the_workers_ends_their_threads() {
        let workers = Workers::new(3);
        assert!(meet(&workers, |_| ()));
        let shared = Arc::downgrade(&workers.shared);
        drop(workers);
        // Every helper held the shared state; they were joined, so none holds it now.
        assert!(shared.upgrade().is_none());
    }
}
