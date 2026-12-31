use crate::errno::Errno;
pub(crate) use crate::fpu::FxState;
use core::arch::asm;
use core::cell::UnsafeCell;

use crate::debug::{self, Level};
use crate::process_abi::{MAX_MESSAGE_BYTES, RUN_FAULT, WAIT_PENDING};
use crate::vm::{self, UserSpace};
use crate::{audio, fs, timer, tty};

use crate::process_abi as abi;
use alloc::vec::Vec;
mod threads;
pub(crate) use threads::thread_call;
const MAILBOX_CAPACITY: usize = 32;

// Register order matches the interrupt and syscall stubs in boot.asm.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct UserFrame {
    r15_through_rbp: [u64; 9],
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    rbx: u64,
    pub rax: u64,
    rip: u64,
    cs: u64,
    flags: u64,
    rsp: u64,
    ss: u64,
}

unsafe extern "C" {
    fn user_resume(frame: *const UserFrame, fpu: *const FxState, root: u64);
    fn user_leave(status: i64) -> !;
}

#[derive(Clone, Copy)]
enum State {
    Ready,
    Sleep(timer::Deadline),
    Wait(u32),
    Receive,
    Join(u64),
    Word(u64, Option<timer::Deadline>),
    Done(i64),
}

impl State {
    fn deadline(self) -> Option<timer::Deadline> {
        match self {
            Self::Sleep(end) | Self::Word(_, Some(end)) => Some(end),
            _ => None,
        }
    }
}

struct Message {
    sender: u32,
    length: usize,
    bytes: [u8; MAX_MESSAGE_BYTES],
}

#[derive(Default)]
struct Inbox {
    queue: alloc::collections::VecDeque<Message>,
}

// Адресное пространство и почтовый ящик общие для всех потоков процесса.
// status хранит результат всего процесса, даже если потоков уже не осталось.
struct Process {
    shared: Option<SharedRegion>,
    path: [u8; 96],
    started: u64,
    cycles: u64,
    pid: u32,
    parent: Option<u32>,
    terminal: Option<u32>,
    space: Option<alloc::sync::Arc<UserSpace>>,
    status: Option<i64>,
    threads: Vec<Option<Thread>>,
    selected: usize,
    kernel_owner: Option<usize>,
    next_tid: u64,
    inbox: Inbox,
}

// TID сохраняет смысл после выхода до получения результата через join.
// Индекс в массиве threads можно повторно выдать другому потоку.
struct Thread {
    owner: Option<usize>,
    tid: u64,
    stack: Option<(u64, u64)>,
    detached: bool,
    frame: UserFrame,
    fpu: FxState,
    state: State,
}

impl Process {
    fn new(pid: u32, parent: Option<u32>, image: Image) -> Self {
        let mut threads = alloc::vec![None::<Thread>];
        threads[0] = Some(Thread::new(
            1,
            image.entry,
            image.stack,
            image.argc as u64,
            image.argv,
            None,
        ));
        Self {
            shared: None,
            kernel_owner: None,
            pid,
            parent,
            path: image.path,
            started: timer::elapsed_nanos(),
            cycles: 0,
            terminal: None,
            space: Some(alloc::sync::Arc::new(image.space)),
            status: None,
            threads,
            selected: 0,
            next_tid: 2,
            inbox: Inbox::default(),
        }
    }
}

pub(crate) struct Image {
    pub path: [u8; 96],
    pub space: UserSpace,
    pub entry: u64,
    pub stack: u64,
    pub argc: usize,
    pub argv: u64,
}

struct SharedRegion {
    bytes: usize,
    mapped: bool,
    _pages: vm::SharedPages,
}

// Адрес буфера определяется слотом сеанса. После освобождения слота
// новый процесс может получить тот же адрес с другими физическими страницами.
fn shared_address(slot: usize) -> u64 {
    vm::SHARED_BASE + slot as u64 * vm::SHARED_STRIDE as u64
}

struct Session {
    tasks: Vec<Option<Process>>,
    current: [Option<usize>; MAX_CPUS],
    next: usize,
    test_remaining: usize,
    test_failed: bool,
    test_cpus: crate::scheduler::CpuMask,
    test_peak: usize,
    thread_peak: usize,
    next_pid: u32,
    foreground: Option<u32>,
}

impl Session {
    // A signal or exit may leave the cached deadline too early. Recompute
    // it in the same pass as waking sleepers, under the session lock.
    fn wake_expired(&mut self, now: u64) {
        if now < NEXT_TIMEOUT.load(Ordering::Relaxed) {
            return;
        }
        let mut next = u64::MAX;
        for task in self.tasks.iter_mut().flatten() {
            for thread in task.threads.iter_mut().flatten() {
                if let Some(end) = thread.state.deadline() {
                    if end.expired_at(now) {
                        // Both SLEEP and a timed-out WAIT_WORD return zero.
                        thread.frame.rax = 0;
                        thread.state = State::Ready;
                    } else {
                        next = next.min(end.as_nanos());
                    }
                }
            }
        }
        NEXT_TIMEOUT.store(next, Ordering::Release);
    }

    fn index(&self, pid: u32) -> Option<usize> {
        self.tasks
            .iter()
            .position(|task| task.as_ref().is_some_and(|task| task.pid == pid))
    }

    fn add(&mut self, parent: Option<u32>, image: Image) -> Result<u32, Errno> {
        let index = self
            .tasks
            .iter()
            .position(Option::is_none)
            .unwrap_or(self.tasks.len());
        if index == self.tasks.len() {
            self.tasks.try_reserve(1).map_err(|_| Errno::ENOMEM)?;
            self.tasks.push(None);
        }
        let pid = self.next_pid;
        self.next_pid = pid.checked_add(1).ok_or(Errno::EAGAIN)?;
        fs::prepare_task(index)?;
        self.tasks[index] = Some(Process::new(pid, parent, image));
        Ok(pid)
    }

    fn current(&mut self) -> &mut Process {
        self.tasks[self.current[cpu()].unwrap()].as_mut().unwrap()
    }

    fn complete_switch(&mut self, slot: usize) {
        let id = cpu();
        let task = self.tasks[slot].as_mut().unwrap();
        if task.kernel_owner == Some(id) {
            task.kernel_owner = None;
        }
        for thread in task.threads.iter_mut().flatten() {
            if thread.owner == Some(id) {
                thread.owner = None;
                break;
            }
        }
        self.current[cpu()] = None;
        let Some(status) = self.tasks[slot].as_ref().unwrap().status else {
            return;
        };
        self.finish(slot, status);
    }

    fn finish(&mut self, slot: usize, status: i64) {
        if self.current.contains(&Some(slot)) {
            self.tasks[slot].as_mut().unwrap().status = Some(status);
            return;
        }
        let task = self.tasks[slot].as_mut().unwrap();
        let (pid, parent) = (task.pid, task.parent);
        // The exited task's address space is no longer active.
        task.status = Some(status);
        task.threads = Vec::new();
        task.inbox = Inbox::default();
        task.space = None;
        fs::reset_task(slot);
        audio::reset_process(pid);
        if self.foreground == Some(pid) {
            self.foreground = None;
        }
        if tty::shell() == Some(pid) {
            tty::close();
            for child in 0..self.tasks.len() {
                if self.tasks[child]
                    .as_ref()
                    .is_some_and(|task| task.terminal == Some(pid) && task.space.is_some())
                {
                    self.finish(child, 143);
                }
            }
        }
        if status == i64::MIN {
            debug::log(Level::Warn, format_args!("user task {pid} faulted"));
        } else {
            debug::log(
                Level::Info,
                format_args!("user task {pid} exited with status {status}"),
            );
        }
        if let Some(parent_slot) = parent.and_then(|pid| self.index(pid)) {
            let parent = self.tasks[parent_slot].as_mut().unwrap();
            parent.wake(|s| matches!(s,State::Wait(id) if id==pid), usize::MAX);
        } else if slot != 0 {
            self.tasks[slot] = None;
        }
        for child in &mut self.tasks {
            if let Some(task) = child
                && task.parent == Some(pid)
            {
                if task.space.is_none() {
                    *child = None;
                } else {
                    task.parent = None;
                }
            }
        }
    }
}

struct SessionCell(UnsafeCell<Session>);

use crate::scheduler::MAX_CPUS;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
static RUNNING: AtomicBool = AtomicBool::new(false);
static LOCK: AtomicBool = AtomicBool::new(false);
// Writers hold LOCK. The interrupt path can skip both LOCK and the HPET
// MMIO reads when no timed sleepers can require an early scheduling point.
static NEXT_TIMEOUT: AtomicU64 = AtomicU64::new(u64::MAX);

fn expired_time() -> Option<u64> {
    let next = NEXT_TIMEOUT.load(Ordering::Acquire);
    if next == u64::MAX {
        return None;
    }
    let now = timer::elapsed_nanos();
    (now >= next).then_some(now)
}

pub(crate) fn timeout_due() -> bool {
    expired_time().is_some()
}

fn cpu() -> usize {
    crate::smp::current_cpu_index().unwrap_or(0)
}

// LOCK protects the session and mailboxes. No borrows survive dispatch.
unsafe impl Sync for SessionCell {}

static SESSION: SessionCell = SessionCell(UnsafeCell::new(Session {
    tasks: Vec::new(),
    current: [None; MAX_CPUS],
    next: 0,
    test_remaining: 0,
    test_failed: false,
    test_cpus: crate::scheduler::CpuMask::EMPTY,
    test_peak: 0,
    thread_peak: 0,
    next_pid: 1,
    foreground: None,
}));

fn with_session<T>(operation: impl FnOnce(&mut Session) -> T) -> T {
    let _guard = crate::smp::lock(&LOCK);
    operation(unsafe { &mut *SESSION.0.get() })
}

pub(crate) fn run(image: Image) -> i64 {
    run_session(image, Vec::new(), false)
}

pub(crate) fn run_session(image: Image, peers: Vec<Image>, test: bool) -> i64 {
    unsafe { asm!("cli", options(nomem, nostack)) };
    with_session(|session| {
        assert!(session.tasks.iter().all(Option::is_none));
        NEXT_TIMEOUT.store(u64::MAX, Ordering::Release);
        session.next = 0;
        session.thread_peak = 0;
        session.test_failed = false;
        session.add(None, image).expect("initial task");
        if !peers.is_empty() {
            session.test_remaining = peers.len() + 1;
            session.test_cpus = crate::scheduler::CpuMask::EMPTY;
            session.test_peak = 0;
            for peer in peers {
                session.add(None, peer).expect("SMP test process");
            }
        }
    });
    RUNNING.store(true, Ordering::Release);
    dispatch(0);
    // Remote owners must restore kernel CR3 before dropping any user pages.
    while with_session(|s| s.current.iter().any(Option::is_some)) {
        unsafe { asm!("sti; hlt; cli", options(nostack)) };
    }
    let status = with_session(|s| {
        if test {
            debug::log(
                Level::Info,
                format_args!("Peak CPUs in one process: {}", s.thread_peak),
            );
            if s.test_cpus == crate::scheduler::CpuMask::EMPTY
                && crate::smp::online_count() > 1
                && s.thread_peak < 2
            {
                s.test_failed = true;
            }
        }
        if s.test_cpus != crate::scheduler::CpuMask::EMPTY {
            let mask = s.test_cpus;
            debug::log(
                Level::Info,
                format_args!("SMP userspace CPU mask {mask:x?}, peak {}", s.test_peak),
            );
            s.test_cpus = crate::scheduler::CpuMask::EMPTY;
            if s.test_failed || (crate::smp::online_count() > 1 && s.test_peak < 2) {
                return 1;
            }
        }
        if test && s.test_failed {
            return 1;
        }
        s.tasks[0].as_ref().unwrap().status.unwrap()
    });
    with_session(|session| {
        for (slot, task) in session.tasks.iter_mut().enumerate() {
            if let Some(task) = task.as_ref() {
                audio::reset_process(task.pid);
            }
            *task = None;
            fs::reset_task(slot);
        }
        session.tasks.clear();
        session.foreground = None;
    });
    tty::close();
    unsafe { asm!("sti", options(nomem, nostack)) };
    status
}

pub(crate) fn dispatch(id: usize) {
    while RUNNING.load(Ordering::Acquire) {
        if id == 0 {
            crate::usb::poll();
        }
        let expired = expired_time();
        let step = with_session(|s| {
            if !RUNNING.load(Ordering::Acquire) {
                return None;
            }
            if let Some(now) = expired {
                s.wake_expired(now);
            }
            let count = s.tasks.len();
            for offset in 0..s.tasks.len() {
                let slot = (s.next + offset) % count;
                let Some(task) = &mut s.tasks[slot] else {
                    continue;
                };
                if task.status.is_some() {
                    continue;
                }
                if let Some(index) = task.schedule(id) {
                    let thread = task.threads[index].as_ref().unwrap();
                    s.current[id] = Some(slot);
                    s.thread_peak = s
                        .thread_peak
                        .max(s.current.iter().filter(|x| **x == Some(slot)).count());
                    s.next = (slot + 1) % count;
                    return Some((
                        slot,
                        thread.frame,
                        thread.fpu,
                        task.space.as_ref().unwrap().clone(),
                    ));
                }
            }
            None
        });
        let Some((slot, frame, fpu, space)) = step else {
            if id != 0 {
                return;
            }
            unsafe { asm!("sti; hlt; cli", options(nostack)) };
            continue;
        };
        fs::select_task(slot);
        let start = unsafe { core::arch::x86_64::_rdtsc() };
        vm::run_direct(&space, || unsafe {
            user_resume(&frame, &fpu, space.root())
        });
        drop(space);
        let elapsed = unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(start);
        with_session(|s| {
            let task = s.tasks[slot].as_mut().unwrap();
            task.cycles = task.cycles.wrapping_add(elapsed);
            if s.test_remaining != 0 {
                s.test_cpus.insert(id);
                s.test_peak = s.test_peak.max(s.current.iter().flatten().count());
                if let Some(status) = task.status
                    && s.current.iter().filter(|x| **x == Some(slot)).count() == 1
                {
                    s.test_failed |= status != 0;
                    s.test_remaining -= 1;
                    if s.test_remaining == 0 {
                        RUNNING.store(false, Ordering::Release);
                    }
                }
            } else if slot == 0 && task.status.is_some() {
                RUNNING.store(false, Ordering::Release);
            }
            s.complete_switch(slot);
        });
    }
}

// The owner keeps validation and use of user addresses in one critical
// section. A blocking syscall bypasses leave_kernel via user_leave, so
// complete_switch also releases ownership once the kernel CR3 is restored.
pub(crate) fn enter_kernel() {
    let id = cpu();
    while !with_session(|s| {
        let task = s.current();
        if task.kernel_owner.is_some() {
            return false;
        }
        task.kernel_owner = Some(id);
        true
    }) {
        crate::smp::poll_tlb();
        core::hint::spin_loop();
    }
}
pub(crate) fn leave_kernel() {
    with_session(|s| s.current().kernel_owner = None);
}
pub(crate) fn active() -> bool {
    with_session(|session| session.current[cpu()].is_some())
}

pub(crate) fn display_owner() -> bool {
    with_session(|session| match session.current[cpu()] {
        None => true,
        Some(slot) => match session.foreground {
            None => slot == 0,
            Some(pid) => session.tasks[slot].as_ref().unwrap().pid == pid,
        },
    })
}

pub(crate) fn compositor() -> bool {
    with_session(|session| session.current[cpu()] == Some(0))
}

pub(crate) fn spawn_foreground(image: Image) -> i64 {
    with_session(|session| {
        if session.foreground.is_some() {
            return Err(Errno::EBUSY);
        }
        let parent = session.current().pid;
        let pid = session.add(Some(parent), image)?;
        session.foreground = Some(pid);
        Ok(i64::from(pid))
    })
    .unwrap_or_else(Errno::neg)
}

pub(crate) fn pid(parent: bool) -> i64 {
    with_session(|session| {
        let task = session.current();
        i64::from(if parent {
            task.parent.unwrap_or(0)
        } else {
            task.pid
        })
    })
}

pub(crate) fn attached_to_terminal() -> bool {
    with_session(|session| session.current().terminal.is_some())
}

pub(crate) fn spawn(image: Image, new_terminal: bool) -> i64 {
    if new_terminal && tty::shell().is_some() {
        return Errno::EBUSY.neg();
    }
    with_session(|session| {
        let current = session.current();
        let (parent, inherited_terminal) = (current.pid, current.terminal);
        let pid = session.add(Some(parent), image)?;
        let slot = session.index(pid).unwrap();
        session.tasks[slot].as_mut().unwrap().terminal = if new_terminal {
            tty::start(pid);
            Some(pid)
        } else {
            inherited_terminal
        };
        Ok(i64::from(pid))
    })
    .unwrap_or_else(Errno::neg)
}

pub(crate) fn terminate(pid: u64) -> i64 {
    let Ok(pid) = u32::try_from(pid) else {
        return Errno::ECHILD.neg();
    };
    with_session(|session| {
        let parent = session.current().pid;
        let Some(slot) = session.index(pid) else {
            return Errno::ECHILD.neg();
        };
        let target = session.tasks[slot].as_ref().unwrap();
        if target.parent != Some(parent) {
            return Errno::ECHILD.neg();
        }
        if target.space.is_some() {
            session.finish(slot, 143);
        }
        0
    })
}

// Здесь ещё активен CR3 завершающейся задачи. Освобождение её таблиц
// отложено до возврата в планировщик через user_leave.
pub(crate) fn exit(status: i64) -> ! {
    with_session(|session| {
        session.current().status.get_or_insert(status);
    });
    unsafe { user_leave(0) }
}

// Стек обработчика будет использовать следующая задача. Сохраняем копии
// регистров и состояния FPU, чтобы при возобновлении не читать этот стек.
fn suspend(frame: &UserFrame, fpu: &FxState, state: State) -> ! {
    with_session(|session| {
        // Recheck under the same lock as the transition to sleep.
        let state = match state {
            State::Receive if !session.current().inbox.queue.is_empty() => State::Ready,
            State::Wait(pid)
                if session
                    .index(pid)
                    .is_none_or(|i| session.tasks[i].as_ref().unwrap().space.is_none()) =>
            {
                State::Ready
            }
            other => other,
        };
        let task = session.current();
        let task = task.running_mut();
        task.frame = *frame;
        task.fpu = *fpu;
        task.state = state;
        if let Some(end) = state.deadline() {
            NEXT_TIMEOUT.fetch_min(end.as_nanos(), Ordering::Release);
        }
    });
    unsafe { user_leave(0) }
}

pub(crate) fn preempt(frame: &UserFrame, fpu: &FxState) -> ! {
    suspend(frame, fpu, State::Ready)
}

pub(crate) fn sleep(frame: &mut UserFrame, fpu: &FxState, deadline: timer::Deadline) -> ! {
    frame.rax = 0;
    suspend(frame, fpu, State::Sleep(deadline))
}

pub(crate) fn wait(frame: &mut UserFrame, fpu: &FxState) -> i64 {
    let Ok(pid) = u32::try_from(frame.rdi) else {
        return Errno::ECHILD.neg();
    };
    let blocking = frame.rsi;
    if blocking > 1 {
        return Errno::EINVAL.neg();
    }
    let result = with_session(|session| {
        let parent = session.current().pid;
        let Some(slot) = session.index(pid) else {
            return Errno::ECHILD.neg();
        };
        let task = session.tasks[slot].as_ref().unwrap();
        if task.parent != Some(parent) {
            return Errno::ECHILD.neg();
        }
        if let Some(status) = task.status.filter(|_| task.space.is_none()) {
            // После выхода клиента буфер ещё доступен композитору. Сначала снимаем
            // это отображение, затем разрешаем SharedPages вернуть фреймы аллокатору.
            if let Some(region) = &session.tasks[slot].as_ref().unwrap().shared {
                if region.mapped
                    && session.tasks[0]
                        .as_ref()
                        .unwrap()
                        .space
                        .as_ref()
                        .unwrap()
                        .unmap_shared(shared_address(slot), &region._pages)
                        .is_err()
                {
                    return Errno::EFAULT.neg();
                }
            }
            session.tasks[slot] = None;
            return if status == i64::MIN {
                RUN_FAULT as i64
            } else {
                i64::from(status as u32)
            };
        }
        WAIT_PENDING as i64
    });
    if result == WAIT_PENDING as i64 && blocking != 0 {
        frame.rax = WAIT_PENDING;
        suspend(frame, fpu, State::Wait(pid));
    }
    result
}

pub(crate) fn send(pid: u64, address: u64, length: u64) -> i64 {
    let Ok(pid) = u32::try_from(pid) else {
        return Errno::ESRCH.neg();
    };
    if length == 0 || length > MAX_MESSAGE_BYTES as u64 {
        return Errno::EMSGSIZE.neg();
    }
    fs::with_input(address, length, |bytes| {
        with_session(|session| {
            let sender = session.current().pid;
            let index = session.index(pid).ok_or(Errno::ESRCH)?;
            let receiver = session.tasks[index].as_mut().unwrap();
            if receiver.status.is_some() {
                return Err(Errno::ESRCH);
            }
            let inbox = &mut receiver.inbox;
            if inbox.queue.len() == MAILBOX_CAPACITY {
                return Err(Errno::EAGAIN);
            }
            inbox.queue.try_reserve(1).map_err(|_| Errno::ENOMEM)?;
            let mut message = Message {
                sender,
                length: bytes.len(),
                bytes: [0; MAX_MESSAGE_BYTES],
            };
            message.bytes[..bytes.len()].copy_from_slice(bytes);
            inbox.queue.push_back(message);
            receiver.wake(|s| matches!(s, State::Receive), 1);
            Ok(0)
        })
    })
    .unwrap_or_else(Errno::neg)
}

pub(crate) fn receive(frame: &mut UserFrame, fpu: &FxState) -> i64 {
    let (address, capacity, sender, blocking) = (frame.rdi, frame.rsi, frame.rdx, frame.rcx);
    if capacity == 0 || capacity > MAX_MESSAGE_BYTES as u64 || blocking > 1 {
        return Errno::EINVAL.neg();
    }
    if !vm::user_buffer(address, capacity, true) || !vm::user_buffer(sender, 4, true) {
        return Errno::EFAULT.neg();
    }
    let result = with_session(|session| {
        let inbox = &mut session.current().inbox;
        if inbox.queue.is_empty() {
            return 0;
        }
        let message = inbox.queue.front().unwrap();
        let length = message.length;
        if length as u64 > capacity {
            return Errno::EMSGSIZE.neg();
        }
        unsafe {
            core::ptr::copy_nonoverlapping(message.bytes.as_ptr(), address as *mut u8, length);
            (sender as *mut u32).write_unaligned(message.sender);
        }
        inbox.queue.pop_front();
        length as i64
    });
    if result == 0 && blocking != 0 {
        frame.rax = 0;
        suspend(frame, fpu, State::Receive);
    }
    result
}

// The client owns writes. Its compositor gets a read-only alias that remains
// mapped until the compositor reaps the client, even if the client exits.
pub(crate) fn shared_create(bytes: u64) -> i64 {
    if bytes == 0 || bytes > vm::SHARED_STRIDE as u64 {
        return Errno::EINVAL.neg();
    }
    let bytes = bytes as usize;
    with_session(|session| {
        let slot = session.current[cpu()].unwrap();
        let compositor = session.tasks[0].as_ref().unwrap();
        let task = session.tasks[slot].as_ref().unwrap();
        if task.parent != Some(compositor.pid) || session.foreground == Some(task.pid) {
            return Errno::EACCES.neg();
        }
        if let Some(region) = &session.tasks[slot].as_ref().unwrap().shared {
            return if region.bytes == bytes {
                shared_address(slot) as i64
            } else {
                Errno::EBUSY.neg()
            };
        }
        if compositor.space.is_none() {
            return Errno::ESRCH.neg();
        };
        let writer = task.space.as_ref().unwrap();
        let address = shared_address(slot);
        let Ok(pages) = vm::SharedPages::new(bytes) else {
            return Errno::ENOMEM.neg();
        };
        if writer.map_shared(address, &pages, true).is_err() {
            return Errno::ENOMEM.neg();
        }
        // Install the reader alias on its owning CPU during lookup.
        session.tasks[slot].as_mut().unwrap().shared = Some(SharedRegion {
            bytes,
            mapped: false,
            _pages: pages,
        });
        address as i64
    })
}

pub(crate) fn shared_lookup(pid: u64, bytes: u64) -> i64 {
    let Ok(pid) = u32::try_from(pid) else {
        return Errno::ESRCH.neg();
    };
    with_session(|session| {
        if session.current[cpu()] != Some(0) {
            return Errno::EACCES.neg();
        }
        let Some(slot) = session.index(pid) else {
            return Errno::ESRCH.neg();
        };
        let reader = session.tasks[0]
            .as_ref()
            .unwrap()
            .space
            .as_ref()
            .unwrap()
            .clone();
        match &mut session.tasks[slot].as_mut().unwrap().shared {
            Some(region) if region.bytes as u64 == bytes => {
                let address = shared_address(slot);
                if !region.mapped {
                    if reader.map_shared(address, &region._pages, false).is_err() {
                        return Errno::ENOMEM.neg();
                    }
                    region.mapped = true;
                }
                address as i64
            }
            _ => Errno::EINVAL.neg(),
        }
    })
}

// Fixed-width C layout. No padding, pointers, or kernel addresses cross the ABI.
#[repr(C)]
#[derive(Clone, Copy)]
struct ProcessInfo {
    cycles: u64,
    started_ns: u64,
    pid: u32,
    parent: u32,
    private_pages: u32,
    descriptors: u32,
    state: u32,
    shared_pages: u32,
    path: [u8; 96],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Snapshot {
    tsc: u64,
    uptime_ns: u64,
    disks: [u64; 2],
    frames: u32,
    free: u32,
    cpus: u32,
    usb: u32,
    tasks: [ProcessInfo; 8],
}

pub(crate) fn snapshot(address: u64, length: u64) -> i64 {
    // One record preserves the original ABI. Larger buffers receive an
    // array of records and the number needed for a complete sample.
    let stride = size_of::<Snapshot>();
    if length == 0 || !length.is_multiple_of(stride as u64) {
        return Errno::EINVAL.neg();
    }
    fs::with_output(address, length, |out| {
        // All fields are integers, including the empty PID sentinel.
        let mut data: Snapshot = unsafe { core::mem::zeroed() };
        data.tsc = unsafe { core::arch::x86_64::_rdtsc() };
        data.uptime_ns = timer::elapsed_nanos();
        data.disks = fs::mounted_bytes();
        data.frames = crate::mem::MANAGED_FRAMES.load(core::sync::atomic::Ordering::Relaxed) as u32;
        data.free = crate::mem::free_frame_count().map_err(|_| Errno::EIO)? as u32;
        data.cpus = crate::smp::online_count().max(1) as u32;
        data.usb = crate::usb::device_count() as u32;
        with_session(|session| {
            let width = data.tasks.len();
            let needed = session.tasks.len().div_ceil(width);
            for (batch, buffer) in out.chunks_exact_mut(stride).take(needed).enumerate() {
                data.tasks = unsafe { core::mem::zeroed() };
                let first = batch * width;
                for (i, task) in session.tasks[first..].iter().take(width).enumerate() {
                    let slot = first + i;
                    let Some(task) = task else { continue };
                    let Some(space) = &task.space else { continue };
                    data.tasks[i] = ProcessInfo {
                        cycles: task.cycles,
                        started_ns: task.started,
                        pid: task.pid,
                        parent: task.parent.unwrap_or(0),
                        private_pages: space.private_pages.load(Ordering::Relaxed),
                        descriptors: fs::descriptor_count(slot),
                        shared_pages: task
                            .shared
                            .as_ref()
                            .map_or(0, |s| s.bytes.div_ceil(vm::PAGE_SIZE) as u32),
                        state: task
                            .threads
                            .iter()
                            .flatten()
                            .map(|t| match t.state {
                                State::Ready => 1,
                                State::Sleep(_) => 2,
                                State::Wait(_) | State::Join(_) | State::Word(..) => 3,
                                State::Receive => 4,
                                State::Done(_) => u32::MAX,
                            })
                            .min()
                            .unwrap_or(0),
                        path: task.path,
                    };
                }
                unsafe {
                    buffer.as_mut_ptr().cast::<Snapshot>().write_unaligned(data);
                }
            }
            Ok(if out.len() == stride {
                0
            } else {
                needed as i64
            })
        })
    })
    .unwrap_or_else(Errno::neg)
}

pub(crate) fn pci_list(address: u64, length: u64) -> i64 {
    if length == 0 || length > 4096 || length % 8 != 0 {
        return Errno::EINVAL.neg();
    }
    fs::with_output(address, length, |out| {
        let mut count = 0;
        crate::pci::find_device(|dev, interface| {
            let [a, b] = dev.vendor_id.to_le_bytes();
            let [c, d] = dev.device_id.to_le_bytes();
            out[count..count + 8].copy_from_slice(&[
                a,
                b,
                c,
                d,
                dev.class_code,
                dev.subclass,
                interface,
                dev.bus,
            ]);
            count += 8;
            count == out.len()
        });
        Ok((count / 8) as i64)
    })
    .unwrap_or_else(Errno::neg)
}
