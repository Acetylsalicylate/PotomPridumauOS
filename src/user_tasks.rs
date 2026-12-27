//! BSP scheduler for a desktop session. Every switch returns through the
//! kernel's boot stack, so ring-3 tasks can reuse one interrupt stack.

use core::arch::asm;
use core::cell::UnsafeCell;
use core::mem::MaybeUninit;

use crate::debug::{self, Level};
use crate::process_abi::{MAX_MESSAGE_BYTES, RUN_FAULT, WAIT_PENDING};
use crate::vm::{self, UserSpace};
use crate::{audio, fs, timer, tty};

pub(crate) const MAX_TASKS: usize = 8;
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

#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub(crate) struct FxState([MaybeUninit<u8>; 512]);

impl FxState {
    fn initial() -> Self {
        // FXSAVE can leave reserved bytes uninitialized when saving a task.
        let mut bytes = [MaybeUninit::new(0); 512];
        bytes[0].write(0x7f);
        bytes[1].write(0x03);
        bytes[24].write(0x80);
        bytes[25].write(0x1f);
        Self(bytes)
    }
}

unsafe extern "C" {
    fn user_resume(frame: *const UserFrame, fpu: *const FxState, root: u64);
    fn user_leave(status: i64) -> !;
}

#[derive(Clone, Copy)]
enum State {
    Ready,
    Sleep(u64),
    Wait(u32),
    Receive,
    Exited(i64),
}

struct Message {
    sender: u32,
    length: usize,
    bytes: [u8; MAX_MESSAGE_BYTES],
}

impl Message {
    const EMPTY: Self = Self {
        sender: 0,
        length: 0,
        bytes: [0; MAX_MESSAGE_BYTES],
    };
}

struct Mailboxes(UnsafeCell<[[Message; MAILBOX_CAPACITY]; MAX_TASKS]>);

// Accessed with the session on the BSP while interrupts are disabled.
unsafe impl Sync for Mailboxes {}

static MESSAGES: Mailboxes = Mailboxes(UnsafeCell::new(
    [const { [const { Message::EMPTY }; MAILBOX_CAPACITY] }; MAX_TASKS],
));

#[derive(Default)]
struct Inbox {
    head: usize,
    len: usize,
}

struct Task {
    path: [u8; 96],
    started: u64,
    cycles: u64,
    pid: u32,
    parent: Option<u32>,
    terminal: Option<u32>,
    space: Option<UserSpace>,
    frame: UserFrame,
    fpu: FxState,
    state: State,
    inbox: Inbox,
}

impl Task {
    fn new(pid: u32, parent: Option<u32>, image: Image) -> Self {
        Self {
            pid,
            parent,
            path: image.path,
            started: timer::elapsed_nanos(),
            cycles: 0,
            terminal: None,
            space: Some(image.space),
            frame: UserFrame {
                r15_through_rbp: [0; 9],
                rdi: image.argc as u64,
                rsi: image.argv,
                rdx: 0,
                rcx: 0,
                rbx: 0,
                rax: 0,
                rip: image.entry,
                cs: 0x1b,
                flags: 0x202,
                rsp: image.stack,
                ss: 0x23,
            },
            fpu: FxState::initial(),
            state: State::Ready,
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
    _pages: vm::SharedPages,
}

// Адрес буфера определяется слотом сеанса. После освобождения слота
// новый процесс может получить тот же адрес с другими физическими страницами.
fn shared_address(slot: usize) -> u64 {
    vm::SHARED_BASE + slot as u64 * vm::SHARED_STRIDE as u64
}

struct Session {
    shared: [Option<SharedRegion>; MAX_TASKS],
    tasks: [Option<Task>; MAX_TASKS],
    current: Option<usize>,
    next_pid: u32,
    foreground: Option<u32>,
}

impl Session {
    fn index(&self, pid: u32) -> Option<usize> {
        self.tasks
            .iter()
            .position(|task| task.as_ref().is_some_and(|task| task.pid == pid))
    }

    fn add(&mut self, parent: Option<u32>, image: Image) -> Result<u32, i64> {
        let index = self.tasks.iter().position(Option::is_none).ok_or(-11i64)?;
        let pid = self.next_pid;
        self.next_pid = pid.checked_add(1).ok_or(-11i64)?;
        fs::prepare_task(index);
        self.tasks[index] = Some(Task::new(pid, parent, image));
        Ok(pid)
    }

    fn current(&mut self) -> &mut Task {
        self.tasks[self.current.unwrap()].as_mut().unwrap()
    }

    fn complete_switch(&mut self, slot: usize) {
        self.current = None;
        let State::Exited(status) = self.tasks[slot].as_ref().unwrap().state else {
            return;
        };
        self.finish(slot, status);
    }

    fn finish(&mut self, slot: usize, status: i64) {
        let task = self.tasks[slot].as_mut().unwrap();
        let (pid, parent) = (task.pid, task.parent);
        // The exited task's address space is no longer active.
        task.state = State::Exited(status);
        task.space = None;
        fs::reset_task(slot);
        audio::reset_process(pid);
        if self.foreground == Some(pid) {
            self.foreground = None;
        }
        if tty::shell() == Some(pid) {
            tty::close();
            for child in 0..MAX_TASKS {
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
            if matches!(parent.state, State::Wait(waiting) if waiting == pid) {
                parent.state = State::Ready;
            }
        } else if slot != 0 {
            self.tasks[slot] = None;
        }
        for child in &mut self.tasks {
            if let Some(task) = child
                && task.parent == Some(pid)
            {
                if matches!(task.state, State::Exited(_)) {
                    *child = None;
                } else {
                    task.parent = None;
                }
            }
        }
    }
}

struct SessionCell(UnsafeCell<Session>);

// Only the BSP accesses the session, with local interrupts disabled.
unsafe impl Sync for SessionCell {}

static SESSION: SessionCell = SessionCell(UnsafeCell::new(Session {
    shared: [const { None }; MAX_TASKS],
    tasks: [const { None }; MAX_TASKS],
    current: None,
    next_pid: 1,
    foreground: None,
}));

fn with_session<T>(operation: impl FnOnce(&mut Session) -> T) -> T {
    operation(unsafe { &mut *SESSION.0.get() })
}

pub(crate) fn run(image: Image) -> i64 {
    unsafe { asm!("cli", options(nomem, nostack)) };
    with_session(|session| {
        assert!(session.tasks.iter().all(Option::is_none));
        session.add(None, image).expect("initial desktop task");
    });
    let mut next = 0;
    let status = loop {
        crate::usb::poll();
        let step = with_session(|session| {
            if let State::Exited(status) = session.tasks[0].as_ref().unwrap().state {
                return Err(status);
            }
            let now = timer::ticks();
            for offset in 0..MAX_TASKS {
                let slot = (next + offset) % MAX_TASKS;
                let Some(task) = &mut session.tasks[slot] else {
                    continue;
                };
                if matches!(task.state, State::Sleep(deadline) if now >= deadline) {
                    task.state = State::Ready;
                }
                if matches!(task.state, State::Ready) {
                    session.current = Some(slot);
                    return Ok(Some((
                        slot,
                        &raw const task.frame,
                        &raw const task.fpu,
                        task.space.as_ref().unwrap().root(),
                    )));
                }
            }
            Ok(None)
        });
        let Some((slot, frame, fpu, root)) = (match step {
            Ok(step) => step,
            Err(status) => break status,
        }) else {
            unsafe { asm!("sti; hlt; cli", options(nostack)) };
            continue;
        };
        next = (slot + 1) % MAX_TASKS;
        fs::select_task(slot);
        // All desktop tasks run on the BSP. Charge short slices too, including syscalls.
        let start = unsafe { core::arch::x86_64::_rdtsc() };
        unsafe { user_resume(frame, fpu, root) };
        let elapsed = unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(start);
        with_session(|session| {
            let task = session.tasks[slot].as_mut().unwrap();
            task.cycles = task.cycles.wrapping_add(elapsed);
            session.complete_switch(slot)
        });
    };
    with_session(|session| {
        for (slot, task) in session.tasks.iter_mut().enumerate() {
            if let Some(task) = task.as_ref() {
                audio::reset_process(task.pid);
            }
            *task = None;
            fs::reset_task(slot);
        }
        session.shared = [const { None }; MAX_TASKS];
        session.foreground = None;
    });
    tty::close();
    unsafe { asm!("sti", options(nomem, nostack)) };
    status
}

pub(crate) fn with_space<T>(f: impl FnOnce(&UserSpace) -> T) -> T {
    with_session(|session| f(session.current().space.as_ref().unwrap()))
}

pub(crate) fn active() -> bool {
    with_session(|session| session.current.is_some())
}

pub(crate) fn display_owner() -> bool {
    with_session(|session| match session.current {
        None => true,
        Some(slot) => match session.foreground {
            None => slot == 0,
            Some(pid) => session.tasks[slot].as_ref().unwrap().pid == pid,
        },
    })
}

pub(crate) fn compositor() -> bool {
    with_session(|session| session.current == Some(0))
}

pub(crate) fn spawn_foreground(image: Image) -> i64 {
    with_session(|session| {
        if session.foreground.is_some() {
            return Err(-16);
        }
        let parent = session.current().pid;
        let pid = session.add(Some(parent), image)?;
        session.foreground = Some(pid);
        Ok(i64::from(pid))
    })
    .unwrap_or_else(|error| error)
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
        return -16;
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
    .unwrap_or_else(|error| error)
}

pub(crate) fn terminate(pid: u64) -> i64 {
    let Ok(pid) = u32::try_from(pid) else {
        return -10;
    };
    with_session(|session| {
        let parent = session.current().pid;
        let Some(slot) = session.index(pid) else {
            return -10;
        };
        let target = session.tasks[slot].as_ref().unwrap();
        if target.parent != Some(parent) {
            return -10;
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
    with_session(|session| session.current().state = State::Exited(status));
    unsafe { user_leave(0) }
}

// Стек обработчика будет использовать следующая задача. Сохраняем копии
// регистров и состояния FPU, чтобы при возобновлении не читать этот стек.
fn suspend(frame: &UserFrame, fpu: &FxState, state: State) -> ! {
    with_session(|session| {
        let task = session.current();
        task.frame = *frame;
        task.fpu = *fpu;
        task.state = state;
    });
    unsafe { user_leave(0) }
}

pub(crate) fn preempt(frame: &UserFrame, fpu: &FxState) -> ! {
    suspend(frame, fpu, State::Ready)
}

pub(crate) fn sleep(frame: &mut UserFrame, fpu: &FxState, ticks: u64) -> ! {
    frame.rax = 0;
    suspend(
        frame,
        fpu,
        State::Sleep(timer::ticks().saturating_add(ticks)),
    )
}

pub(crate) fn wait(frame: &mut UserFrame, fpu: &FxState) -> i64 {
    let Ok(pid) = u32::try_from(frame.rdi) else {
        return -10;
    };
    let blocking = frame.rsi;
    if blocking > 1 {
        return -22;
    }
    let result = with_session(|session| {
        let parent = session.current().pid;
        let Some(slot) = session.index(pid) else {
            return -10;
        };
        let task = session.tasks[slot].as_ref().unwrap();
        if task.parent != Some(parent) {
            return -10;
        }
        if let State::Exited(status) = task.state {
            // После выхода клиента буфер ещё доступен композитору. Сначала снимаем
            // это отображение, затем разрешаем SharedPages вернуть фреймы аллокатору.
            if let Some(region) = &session.shared[slot] {
                if session.tasks[0]
                    .as_ref()
                    .unwrap()
                    .space
                    .as_ref()
                    .unwrap()
                    .unmap_shared(shared_address(slot), &region._pages)
                    .is_err()
                {
                    return -14;
                }
                session.shared[slot] = None;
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
        return -3;
    };
    if length == 0 || length > MAX_MESSAGE_BYTES as u64 {
        return -90;
    }
    fs::with_input(address, length, |bytes| {
        with_session(|session| {
            let sender = session.current().pid;
            let index = session.index(pid).ok_or(-3i64)?;
            let receiver = session.tasks[index].as_mut().unwrap();
            if matches!(receiver.state, State::Exited(_)) {
                return Err(-3);
            }
            let inbox = &mut receiver.inbox;
            if inbox.len == MAILBOX_CAPACITY {
                return Err(-11);
            }
            let queue_slot = (inbox.head + inbox.len) % MAILBOX_CAPACITY;
            let message = unsafe { &mut (*MESSAGES.0.get())[index][queue_slot] };
            message.sender = sender;
            message.length = bytes.len();
            message.bytes[..bytes.len()].copy_from_slice(bytes);
            inbox.len += 1;
            if matches!(receiver.state, State::Receive) {
                receiver.state = State::Ready;
            }
            Ok(0)
        })
    })
    .unwrap_or_else(|error| error)
}

pub(crate) fn receive(frame: &mut UserFrame, fpu: &FxState) -> i64 {
    let (address, capacity, sender, blocking) = (frame.rdi, frame.rsi, frame.rdx, frame.rcx);
    if capacity == 0 || capacity > MAX_MESSAGE_BYTES as u64 || blocking > 1 {
        return -22;
    }
    if !vm::user_buffer(address, capacity, true) || !vm::user_buffer(sender, 4, true) {
        return -14;
    }
    let result = with_session(|session| {
        let slot = session.current.unwrap();
        let inbox = &mut session.current().inbox;
        if inbox.len == 0 {
            return 0;
        }
        let message = unsafe { &(*MESSAGES.0.get())[slot][inbox.head] };
        let length = message.length;
        if length as u64 > capacity {
            return -90;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(message.bytes.as_ptr(), address as *mut u8, length);
            (sender as *mut u32).write_unaligned(message.sender);
        }
        inbox.head = (inbox.head + 1) % MAILBOX_CAPACITY;
        inbox.len -= 1;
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
        return -22;
    }
    let bytes = bytes as usize;
    with_session(|session| {
        let slot = session.current.unwrap();
        let compositor = session.tasks[0].as_ref().unwrap();
        let task = session.tasks[slot].as_ref().unwrap();
        if task.parent != Some(compositor.pid) || session.foreground == Some(task.pid) {
            return -13;
        }
        if let Some(region) = &session.shared[slot] {
            return if region.bytes == bytes {
                shared_address(slot) as i64
            } else {
                -16
            };
        }
        let Some(reader) = &compositor.space else {
            return -3;
        };
        let writer = task.space.as_ref().unwrap();
        let address = shared_address(slot);
        let Ok(pages) = vm::SharedPages::new(bytes) else {
            return -12;
        };
        if writer.map_shared(address, &pages, true).is_err() {
            return -12;
        }
        // При отказе на втором шаге снимаем первое отображение до того,
        // как локальная переменная pages выйдет из области видимости.
        if reader.map_shared(address, &pages, false).is_err() {
            writer
                .unmap_shared(address, &pages)
                .expect("rollback shared writer");
            return -12;
        }
        session.shared[slot] = Some(SharedRegion {
            bytes,
            _pages: pages,
        });
        address as i64
    })
}

pub(crate) fn shared_lookup(pid: u64, bytes: u64) -> i64 {
    let Ok(pid) = u32::try_from(pid) else {
        return -3;
    };
    with_session(|session| {
        if session.current != Some(0) {
            return -13;
        }
        let Some(slot) = session.index(pid) else {
            return -3;
        };
        match &session.shared[slot] {
            Some(region) if region.bytes as u64 == bytes => shared_address(slot) as i64,
            _ => -22,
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
struct Snapshot {
    tsc: u64,
    uptime_ns: u64,
    disks: [u64; 2],
    frames: u32,
    free: u32,
    cpus: u32,
    usb: u32,
    tasks: [ProcessInfo; MAX_TASKS],
}

pub(crate) fn snapshot(address: u64, length: u64) -> i64 {
    if length != size_of::<Snapshot>() as u64 {
        return -22;
    }
    fs::with_output(address, length, |out| {
        // All fields are integers, including the empty PID sentinel.
        let mut data: Snapshot = unsafe { core::mem::zeroed() };
        data.tsc = unsafe { core::arch::x86_64::_rdtsc() };
        data.uptime_ns = timer::elapsed_nanos();
        data.disks = fs::mounted_bytes();
        data.frames = crate::mem::MANAGED_FRAMES.load(core::sync::atomic::Ordering::Relaxed) as u32;
        data.free = crate::mem::free_frame_count().map_err(|_| -5i64)? as u32;
        data.cpus = crate::smp::online_count() as u32;
        data.usb = crate::usb::device_count() as u32;
        with_session(|session| {
            for (slot, task) in session.tasks.iter().enumerate() {
                let Some(task) = task else { continue };
                let Some(space) = &task.space else { continue };
                data.tasks[slot] = ProcessInfo {
                    cycles: task.cycles,
                    started_ns: task.started,
                    pid: task.pid,
                    parent: task.parent.unwrap_or(0),
                    private_pages: space.private_pages.get(),
                    descriptors: fs::descriptor_count(slot),
                    shared_pages: session.shared[slot]
                        .as_ref()
                        .map_or(0, |s| s.bytes.div_ceil(vm::PAGE_SIZE) as u32),
                    state: match task.state {
                        State::Ready => 1,
                        State::Sleep(_) => 2,
                        State::Wait(_) => 3,
                        State::Receive => 4,
                        State::Exited(_) => continue,
                    },
                    path: task.path,
                };
            }
        });
        unsafe { out.as_mut_ptr().cast::<Snapshot>().write_unaligned(data) };
        Ok(0)
    })
    .unwrap_or_else(|e| e)
}

pub(crate) fn pci_list(address: u64, length: u64) -> i64 {
    if length == 0 || length > 4096 || length % 8 != 0 {
        return -22;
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
    .unwrap_or_else(|e| e)
}
