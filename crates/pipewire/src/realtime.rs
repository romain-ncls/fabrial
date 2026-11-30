//! Real-time priority for the chain's thread, so it gets the processor
//! ahead of everything else, even when the computer is busy. PipeWire's
//! realtime module asks rtkit for it, as it does for PipeWire's own audio
//! threads (one of them runs in fabrial too). The module only raises
//! threads it started, so it starts the chain's thread too.

use std::ffi::{c_int, c_void};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use fabrial_core::live::{Body, Join, Worker};
use pipewire as pw;
use pw::spa::sys as spa;

const LATE: &str = "it may fall behind when the computer is busy";

/// The chain's thread, started by PipeWire's realtime module when it is
/// loaded, and raised to real time once its chain is built. Logs what came
/// of it. The context must outlive the thread.
pub fn worker(context: &pw::context::Context) -> Worker {
    let Some(utils) = ThreadUtils::of(context) else {
        return Worker {
            ready: Box::new(|| {
                eprintln!(
                    "fabrial: no real-time priority for the chain (PipeWire's realtime \
                     module isn't loaded): {LATE}"
                )
            }),
            ..Worker::default()
        };
    };
    Worker {
        spawn: Box::new(move |body| utils.spawn(body)),
        ready: Box::new(move || eprintln!("fabrial: {}", utils.raise_this_thread())),
    }
}

/// The context's thread utilities, which the realtime module provides.
/// Kept as an address, so the chain's thread can take it.
#[derive(Clone, Copy)]
struct ThreadUtils(usize);

impl ThreadUtils {
    fn of(context: &pw::context::Context) -> Option<Self> {
        // SAFETY: a valid context, and a nul-terminated interface name.
        let p = unsafe {
            pw::sys::pw_context_get_object(
                context.as_raw_ptr(),
                spa::SPA_TYPE_INTERFACE_ThreadUtils.as_ptr().cast(),
            )
        };
        (!p.is_null()).then_some(Self(p as usize))
    }

    /// The methods and their object.
    ///
    /// SAFETY: the realtime module's object, alive as long as the context;
    /// its methods table holds every method since its first version.
    unsafe fn methods(self) -> (&'static spa::spa_thread_utils_methods, *mut c_void) {
        let utils = self.0 as *const spa::spa_thread_utils;
        unsafe {
            let methods = &*((*utils).iface.cb.funcs as *const spa::spa_thread_utils_methods);
            (methods, (*utils).iface.cb.data)
        }
    }

    fn spawn(self, body: Body) -> Result<Join> {
        extern "C" fn start(arg: *mut c_void) -> *mut c_void {
            // SAFETY: the box `spawn` leaked for this thread, taken once.
            let body = unsafe { Box::from_raw(arg as *mut Body) };
            // A panic must not unwind into C.
            let _ = catch_unwind(AssertUnwindSafe(body));
            std::ptr::null_mut()
        }
        let item = spa::spa_dict_item {
            key: c"thread.name".as_ptr(),
            value: c"fabrial-chain".as_ptr(),
        };
        let props = spa::spa_dict {
            flags: 0,
            n_items: 1,
            items: &item,
        };
        let arg = Box::into_raw(Box::new(body)) as *mut c_void;
        // SAFETY: see `methods`; `props` lives through the call, and `arg`
        // goes to `start` alone, or back to us if no thread started.
        unsafe {
            let (m, data) = self.methods();
            let (Some(create), Some(join)) = (m.create, m.join) else {
                drop(Box::from_raw(arg as *mut Body));
                return Err(anyhow!("PipeWire's realtime module can't start threads"));
            };
            let thread = create(data, &props, Some(start), arg);
            if thread.is_null() {
                drop(Box::from_raw(arg as *mut Body));
                return Err(anyhow!(
                    "starting the chain's thread: {}",
                    io::Error::last_os_error()
                ));
            }
            let thread = thread as usize;
            Ok(Box::new(move || {
                // SAFETY: as above; the thread is the one `create` started.
                let (_, data) = self.methods();
                join(data, thread as *mut spa::spa_thread, std::ptr::null_mut());
            }))
        }
    }

    /// Asks real-time priority for the calling thread, one step under
    /// PipeWire's audio threads, and says what came of it.
    fn raise_this_thread(self) -> String {
        // The module queues the request to rtkit without waiting for an
        // answer, and nothing makes sure it leaves: in one of the first
        // tries, rtkit never got it. Asking again sends it.
        for _ in 0..4 {
            if let Err(why) = self.acquire() {
                return format!("no real-time priority for the chain ({why}): {LATE}");
            }
            let asked = Instant::now();
            while asked.elapsed() < Duration::from_millis(250) {
                if let Some(prio) = realtime_priority() {
                    return format!("the chain runs at real-time priority {prio}");
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
        format!("no real-time priority for the chain (rtkit didn't grant it): {LATE}")
    }

    fn acquire(self) -> Result<(), String> {
        // SAFETY: see `methods`; the thread is the caller, which the module
        // started.
        unsafe {
            let (m, data) = self.methods();
            let (Some(range), Some(acquire)) = (m.get_rt_range, m.acquire_rt) else {
                return Err("the realtime module can't do it".into());
            };
            let (mut min, mut max): (c_int, c_int) = (0, 0);
            let res = range(data, std::ptr::null(), &mut min, &mut max);
            if res < 0 {
                return Err(io::Error::from_raw_os_error(-res).to_string());
            }
            let prio = (max - 1).max(min);
            let res = acquire(data, libc::pthread_self() as *mut spa::spa_thread, prio);
            if res < 0 {
                return Err(io::Error::from_raw_os_error(-res).to_string());
            }
        }
        Ok(())
    }
}

/// The calling thread's real-time priority, if it has one.
fn realtime_priority() -> Option<c_int> {
    // SAFETY: plain queries about the calling thread (0).
    unsafe {
        let policy = libc::sched_getscheduler(0) & !libc::SCHED_RESET_ON_FORK;
        if policy != libc::SCHED_RR && policy != libc::SCHED_FIFO {
            return None;
        }
        let mut p = libc::sched_param { sched_priority: 0 };
        (libc::sched_getparam(0, &mut p) == 0).then_some(p.sched_priority)
    }
}
