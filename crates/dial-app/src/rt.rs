//! A small runtime for the main thread: background work, timers and async
//! tasks that always resume there, so app state never needs a lock.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};

type Local = Box<dyn FnOnce()>;
type Task = Pin<Box<dyn Future<Output = ()>>>;

thread_local! {
    static NEXT: Cell<u64> = const { Cell::new(1) };
    static LATER: RefCell<HashMap<u64, Local>> = RefCell::new(HashMap::new());
    static TASKS: RefCell<HashMap<u64, Task>> = RefCell::new(HashMap::new());
}

fn next_id() -> u64 {
    NEXT.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    })
}

fn park(f: Local) -> u64 {
    let id = next_id();
    LATER.with(|l| l.borrow_mut().insert(id, f));
    id
}

fn run_parked(id: u64) {
    if let Some(f) = LATER.with(|l| l.borrow_mut().remove(&id)) {
        f();
    }
}

/// Runs `f` on the main thread, from any thread.
pub fn on_main(f: impl FnOnce() + Send + 'static) {
    platform::post(Box::new(f));
}

/// Runs `f` on the main thread once the current event is handled.
pub fn later(f: impl FnOnce() + 'static) {
    let id = park(Box::new(f));
    on_main(move || run_parked(id));
}

/// Runs `f` on the main thread after `secs`.
pub fn after(secs: f64, f: impl FnOnce() + 'static) {
    let id = park(Box::new(f));
    platform::post_after(secs, Box::new(move || run_parked(id)));
}

struct TaskWaker(u64);

impl Wake for TaskWaker {
    fn wake(self: Arc<Self>) {
        let id = self.0;
        on_main(move || poll(id));
    }
}

/// Starts an async task on the main thread; it runs until its first wait at once.
pub fn spawn(task: impl Future<Output = ()> + 'static) {
    let id = next_id();
    TASKS.with(|t| t.borrow_mut().insert(id, Box::pin(task)));
    poll(id);
}

fn poll(id: u64) {
    let Some(mut task) = TASKS.with(|t| t.borrow_mut().remove(&id)) else {
        return;
    };
    let waker = Waker::from(Arc::new(TaskWaker(id)));
    if task
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending()
    {
        TASKS.with(|t| t.borrow_mut().insert(id, task));
    }
}

struct Slot<T> {
    value: Option<T>,
    waker: Option<Waker>,
}

struct Receiver<T>(Arc<Mutex<Slot<T>>>);

impl<T> Future for Receiver<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let mut slot = self.0.lock().unwrap();
        match slot.value.take() {
            Some(v) => Poll::Ready(v),
            None => {
                slot.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

fn channel<T>() -> (impl FnOnce(T), Receiver<T>) {
    let slot = Arc::new(Mutex::new(Slot {
        value: None,
        waker: None,
    }));
    let tx = slot.clone();
    let send = move |v| {
        let waker = {
            let mut s = tx.lock().unwrap();
            s.value = Some(v);
            s.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    };
    (send, Receiver(slot))
}

/// Runs `f` on a thread of its own and waits for its result.
pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (send, recv) = channel();
    std::thread::spawn(move || send(f()));
    recv.await
}

pub async fn sleep(secs: f64) {
    let (send, recv) = channel();
    after(secs, move || send(()));
    recv.await;
}

/// Waits for both.
pub async fn join<A: 'static, B: 'static>(
    a: impl Future<Output = A> + 'static,
    b: impl Future<Output = B> + 'static,
) -> (A, B) {
    let (send, recv) = channel();
    spawn(async move { send(b.await) });
    (a.await, recv.await)
}

/// Fires again and again until dropped or stopped.
pub struct Timer {
    alive: Rc<Cell<bool>>,
    #[cfg(target_os = "macos")]
    inner: objc2::rc::Retained<objc2_foundation::NSTimer>,
}

impl Timer {
    pub fn every(secs: f64, tolerance: f64, f: impl Fn() + 'static) -> Timer {
        let alive = Rc::new(Cell::new(true));
        #[cfg(target_os = "macos")]
        {
            let flag = alive.clone();
            let block =
                block2::RcBlock::new(move |_: std::ptr::NonNull<objc2_foundation::NSTimer>| {
                    if flag.get() {
                        f();
                    }
                });
            let inner = unsafe {
                objc2_foundation::NSTimer::scheduledTimerWithTimeInterval_repeats_block(
                    secs, true, &block,
                )
            };
            inner.setTolerance(tolerance);
            Timer { alive, inner }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = tolerance;
            let flag = alive.clone();
            spawn(async move {
                loop {
                    sleep(secs).await;
                    if !flag.get() {
                        break;
                    }
                    f();
                }
            });
            Timer { alive }
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.alive.set(false);
        #[cfg(target_os = "macos")]
        self.inner.invalidate();
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use dispatch2::{DispatchQueue, DispatchTime};

    pub fn post(f: Box<dyn FnOnce() + Send>) {
        DispatchQueue::main().exec_async(f);
    }

    pub fn post_after(secs: f64, f: Box<dyn FnOnce() + Send>) {
        let at = DispatchTime::NOW.time((secs.max(0.0) * 1e9) as i64);
        let _ = DispatchQueue::main().after(at, f);
    }
}

/// Elsewhere (tests, previews) the main thread is whoever pumps the queue.
#[cfg(not(target_os = "macos"))]
mod platform {
    use std::sync::{Condvar, Mutex};
    use std::time::{Duration, Instant};

    type Job = Box<dyn FnOnce() + Send>;
    // One queue per pumping thread would let tests run side by side, but jobs
    // arrive from worker threads; tests that pump take `TURN` instead.
    static QUEUE: Mutex<Vec<(Instant, u64, Job)>> = Mutex::new(Vec::new());
    static READY: Condvar = Condvar::new();
    static ORDER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    pub fn post(f: Job) {
        post_after(0.0, f);
    }

    pub fn post_after(secs: f64, f: Job) {
        let n = ORDER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        QUEUE.lock().unwrap().push((
            Instant::now() + Duration::from_secs_f64(secs.max(0.0)),
            n,
            f,
        ));
        READY.notify_all();
    }

    pub fn pump(until: impl Fn() -> bool, limit: Duration) -> bool {
        let end = Instant::now() + limit;
        while !until() {
            let now = Instant::now();
            if now >= end {
                return false;
            }
            let job = {
                let mut q = QUEUE.lock().unwrap();
                let next = q
                    .iter()
                    .enumerate()
                    .filter(|(_, j)| j.0 <= now)
                    .min_by_key(|(_, j)| (j.0, j.1))
                    .map(|(i, _)| i);
                match next {
                    Some(i) => Some(q.swap_remove(i).2),
                    None => {
                        let _ = READY.wait_timeout(q, Duration::from_millis(5)).unwrap();
                        None
                    }
                }
            };
            if let Some(job) = job {
                job();
            }
        }
        true
    }
}

/// Runs queued work until `done`, for tests and previews off macOS.
#[cfg(not(target_os = "macos"))]
pub fn pump(done: impl Fn() -> bool, limit: std::time::Duration) -> bool {
    platform::pump(done, limit)
}
