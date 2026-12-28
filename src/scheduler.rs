use core::arch::asm;
use core::cell::UnsafeCell;
use core::hint::spin_loop;
use core::sync::atomic::{AtomicBool, Ordering};

use alloc::{boxed::Box, vec::Vec};
// xAPIC has an eight-bit destination field.
pub const MAX_CPUS: usize = 256;
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct CpuMask([u64; MAX_CPUS / 64]);
impl CpuMask {
    pub const EMPTY: Self = Self([0; MAX_CPUS / 64]);
    pub fn single(cpu: usize) -> Self {
        let mut mask = Self::EMPTY;
        mask.insert(cpu);
        mask
    }
    pub fn insert(&mut self, cpu: usize) {
        self.0[cpu / 64] |= 1 << (cpu % 64);
    }
    pub fn contains(self, cpu: usize) -> bool {
        self.0[cpu / 64] & (1 << (cpu % 64)) != 0
    }
}
const STACK_WORDS: usize = 1024;
const LEVELS: usize = 4;
const QUANTA: [u8; LEVELS] = [1, 2, 4, 8];
const AGING_TICKS: u64 = 500;
const UNUSED: u8 = 0;
const RUNNABLE: u8 = 1;
const RUNNING: u8 = 2;
const NO_TASK: usize = usize::MAX;

pub type TaskEntry = fn() -> !;

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct FpuState([u8; 512]);

impl FpuState {
    const fn new() -> Self {
        let mut bytes = [0; 512];
        bytes[0] = 0x7F;
        bytes[1] = 0x03;
        bytes[24] = 0x80;
        bytes[25] = 0x1F;
        Self(bytes)
    }
}

#[repr(C)]
pub(crate) struct SwitchContext {
    pub(crate) stack: usize,
    pub(crate) fpu_state: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TaskId(usize);

impl TaskId {
    pub const fn index(self) -> usize {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SchedulerError {
    NotInitialized,
    InvalidAffinity,
    CapacityReached,
}

#[derive(Clone, Copy)]
struct Task {
    state: u8,
    level: u8,
    quantum_left: u8,
    last_cpu: usize,
    affinity: CpuMask,
    saved_stack: usize,
    stack: [u64; STACK_WORDS],
    fpu_state: FpuState,
}

impl Task {
    const fn new() -> Self {
        Self {
            state: UNUSED,
            level: (LEVELS - 1) as u8,
            quantum_left: 0,
            last_cpu: NO_TASK,
            affinity: CpuMask::EMPTY,
            saved_stack: 0,
            stack: [0; STACK_WORDS],
            fpu_state: FpuState::new(),
        }
    }

    fn initialize_context(&mut self, entry: TaskEntry) {
        let stack_end = self.stack.as_mut_ptr() as usize + core::mem::size_of_val(&self.stack);
        let stack_top = (stack_end & !0xF).saturating_sub(8);
        // IRETQ consumes RIP, CS, RFLAGS, RSP and SS in 64-bit mode.
        let context = (stack_top - 20 * core::mem::size_of::<u64>()) as *mut u64;
        unsafe {
            for index in 0..15 {
                context.add(index).write(0);
            }
            context.add(15).write(entry as usize as u64);
            context.add(16).write(0x08);
            context.add(17).write(0x202);
            context.add(18).write(stack_top as u64);
            context.add(19).write(0x10);
        }
        self.saved_stack = context as usize;
        self.state = RUNNABLE;
        self.level = 0;
        self.quantum_left = QUANTA[0];
    }
}

#[derive(Clone, Copy)]
struct Cpu {
    online: bool,
    current: usize,
}

impl Cpu {
    const fn new() -> Self {
        Self {
            online: false,
            current: NO_TASK,
        }
    }
}

struct SchedulerState {
    initialized: bool,
    ticks: u64,
    online_mask: CpuMask,
    // SwitchContext contains raw pointers into a Task across vector growth.
    tasks: Vec<Box<Task>>,
    cpus: [Cpu; MAX_CPUS],
}

impl SchedulerState {
    const fn new() -> Self {
        Self {
            initialized: false,
            ticks: 0,
            online_mask: CpuMask::EMPTY,
            tasks: Vec::new(),
            cpus: [Cpu::new(); MAX_CPUS],
        }
    }
}

struct SharedState(UnsafeCell<SchedulerState>);

unsafe impl Sync for SharedState {}

static STATE: SharedState = SharedState(UnsafeCell::new(SchedulerState::new()));
static LOCKED: AtomicBool = AtomicBool::new(false);

struct SchedulerLock {
    restore_interrupts: bool,
}

impl SchedulerLock {
    fn acquire() -> Self {
        let flags: usize;
        unsafe {
            asm!("pushfq; pop {}; cli", out(reg) flags, options(nomem));
        }
        while LOCKED
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            crate::smp::poll_tlb();
            spin_loop();
        }
        Self {
            restore_interrupts: flags & (1 << 9) != 0,
        }
    }
}

impl Drop for SchedulerLock {
    fn drop(&mut self) {
        LOCKED.store(false, Ordering::Release);
        if self.restore_interrupts {
            unsafe { asm!("sti", options(nomem, nostack)) };
        }
    }
}

fn state_mut() -> &'static mut SchedulerState {
    // Every access is serialized by SchedulerLock with local interrupts disabled.
    unsafe { &mut *STATE.0.get() }
}

/// Initialize the scheduler and register a CPU's boot context as its idle task.
pub(crate) fn register_cpu(cpu: usize) -> Result<(), SchedulerError> {
    if cpu >= MAX_CPUS {
        return Err(SchedulerError::InvalidAffinity);
    }
    let _lock = SchedulerLock::acquire();
    let state = state_mut();
    if state.cpus[cpu].online {
        return Ok(());
    }

    state.initialized = true;
    state
        .tasks
        .try_reserve(1)
        .map_err(|_| SchedulerError::CapacityReached)?;
    let index = state.tasks.len();
    state.tasks.push(Box::new(Task::new()));
    state.online_mask.insert(cpu);
    let boot_task = &mut state.tasks[index];
    boot_task.state = RUNNING;
    boot_task.level = (LEVELS - 1) as u8;
    boot_task.quantum_left = QUANTA[LEVELS - 1];
    boot_task.affinity = CpuMask::single(cpu);
    boot_task.last_cpu = cpu;
    state.cpus[cpu] = Cpu {
        online: true,
        current: index,
    };
    Ok(())
}

/// Add a kernel task; each affinity bit selects a logical CPU.
pub fn spawn(entry: TaskEntry, affinity: CpuMask) -> Result<TaskId, SchedulerError> {
    let _lock = SchedulerLock::acquire();
    let state = state_mut();
    if !state.initialized {
        return Err(SchedulerError::NotInitialized);
    }
    let affinity = CpuMask(core::array::from_fn(|i| {
        affinity.0[i] & state.online_mask.0[i]
    }));
    if affinity == CpuMask::EMPTY {
        return Err(SchedulerError::InvalidAffinity);
    }

    let index = state
        .tasks
        .iter()
        .position(|t| t.state == UNUSED)
        .unwrap_or(state.tasks.len());
    if index == state.tasks.len() {
        state
            .tasks
            .try_reserve(1)
            .map_err(|_| SchedulerError::CapacityReached)?;
        state.tasks.push(Box::new(Task::new()));
    }
    let task = &mut state.tasks[index];
    task.affinity = affinity;
    task.last_cpu = NO_TASK;
    task.initialize_context(entry);
    Ok(TaskId(index))
}

// Only the boot context on CPU 0 can reclaim its own pinned probes.
pub(crate) fn reclaim_boot_probe(id: TaskId) {
    let _lock = SchedulerLock::acquire();
    let state = state_mut();
    let task = &mut state.tasks[id.index()];
    assert!(crate::smp::current_cpu_index().unwrap_or(0) == 0);
    assert!(task.affinity == CpuMask::single(0) && task.state == RUNNABLE);
    task.state = UNUSED;
}

/// Called by the interrupt stubs; returns the stack pointer for the next task.
pub(crate) fn timer_switch(cpu: usize, saved_stack: usize, fpu_saved: *const u8) -> SwitchContext {
    let _lock = SchedulerLock::acquire();
    let state = state_mut();
    if !state.initialized || cpu >= MAX_CPUS || !state.cpus[cpu].online {
        return SwitchContext {
            stack: saved_stack,
            fpu_state: fpu_saved as usize,
        };
    }

    state.ticks = state.ticks.wrapping_add(1);
    let current = state.cpus[cpu].current;
    if current >= state.tasks.len() {
        return SwitchContext {
            stack: saved_stack,
            fpu_state: fpu_saved as usize,
        };
    }

    let running = &mut state.tasks[current];
    running.saved_stack = saved_stack;
    unsafe {
        core::ptr::copy_nonoverlapping(fpu_saved, running.fpu_state.0.as_mut_ptr(), 512);
    }
    running.state = RUNNABLE;
    running.quantum_left = running.quantum_left.saturating_sub(1);
    // Задача израсходовала весь квант. Переводим её на уровень с более
    // низким приоритетом, пока не достигнем последней очереди.
    if running.quantum_left == 0 {
        running.level = (running.level as usize + 1).min(LEVELS - 1) as u8;
        running.quantum_left = QUANTA[running.level as usize];
    }

    // Периодически повышаем приоритет готовых задач, чтобы поток новых
    // задач не вытеснял их из расписания бесконечно.
    if state.ticks % AGING_TICKS == 0 {
        for task in &mut state.tasks {
            if task.state == RUNNABLE && task.level > 0 {
                task.level -= 1;
                task.quantum_left = QUANTA[task.level as usize];
            }
        }
    }

    let loads = core_loads(state);
    let minimum_load = (0..MAX_CPUS)
        .filter(|&index| state.cpus[index].online)
        .map(|index| loads[index])
        .min()
        .unwrap_or(0);
    let overloaded = loads[cpu] > minimum_load.saturating_add(1);
    let mut best: Option<(usize, (u8, u8, usize))> = None;

    for (index, task) in state.tasks.iter().enumerate() {
        if task.state != RUNNABLE || !task.affinity.contains(cpu) {
            continue;
        }
        if overloaded && task.affinity != CpuMask::single(cpu) {
            continue;
        }
        // Кортежи сравниваются слева направо. При равном приоритете предпочитаем
        // задачу, которая уже выполнялась на этом CPU, затем меньший остаток кванта.
        let score = (
            task.level,
            u8::from(task.last_cpu != cpu),
            task.quantum_left as usize,
        );
        if best.is_none_or(|(_, current_score)| score < current_score) {
            best = Some((index, score));
        }
    }

    let Some((next, _)) = best else {
        let task = &mut state.tasks[current];
        task.state = RUNNING;
        return SwitchContext {
            stack: saved_stack,
            fpu_state: task.fpu_state.0.as_ptr() as usize,
        };
    };
    let task = &mut state.tasks[next];
    task.state = RUNNING;
    task.last_cpu = cpu;
    task.quantum_left = task.quantum_left.max(1);
    state.cpus[cpu].current = next;
    SwitchContext {
        stack: task.saved_stack,
        fpu_state: task.fpu_state.0.as_ptr() as usize,
    }
}

fn core_loads(state: &SchedulerState) -> [usize; MAX_CPUS] {
    let mut loads = [0; MAX_CPUS];
    for task in &state.tasks {
        if task.state != UNUSED && task.last_cpu < MAX_CPUS {
            loads[task.last_cpu] += 1;
        }
    }
    loads
}

/// Return a bit mask of CPUs currently registered with the scheduler.
pub fn online_cpu_mask() -> CpuMask {
    let _lock = SchedulerLock::acquire();
    state_mut().online_mask
}
