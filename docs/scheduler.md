# Kernel Task Scheduler

The scheduler implementation is in
[`src/scheduler.rs`](../src/scheduler.rs). It provides preemptive kernel tasks,
an MLFQ-style priority policy, CPU affinity, and SMP scheduling points.

## MLFQ policy

The scheduler has four priority levels. New tasks start at the highest
priority. The allotments are 1, 2, 4, and 8 scheduler ticks for levels 0
through 3. A task that consumes its allotment is demoted one level, up to the
lowest-priority level.

Runnable tasks are considered in priority order. Every 500 scheduling
interrupts, runnable tasks below the top level are promoted by one level to
avoid indefinite starvation. This is a compact MLFQ policy, not a complete
implementation of Windows scheduling: it has no user/kernel priority classes,
priority boosts, wait queues, or blocking/yield system calls.

The scheduler currently scans a growable task table rather than maintaining
separate queue data structures. At each scheduling interrupt it selects the
best eligible runnable task.

## Creating tasks

The public API is `scheduler::spawn`. A task entry is a plain Rust function
with return type `!`, because there is no exit or join API yet.

```rust
fn background_worker() -> ! {
    loop {
        // Do bounded work, then allow interrupts to preempt the task.
    }
}

let affinity = scheduler::online_cpu_mask();
let task_id = scheduler::spawn(background_worker, affinity)?;
```

The affinity argument is a bit mask: bit `n` permits execution on logical CPU
`n`. `online_cpu_mask()` returns the CPUs registered with the scheduler. A
mask with no online CPU is rejected. The returned `TaskId` exposes its table
index through `index()`.

The kernel allocates a boot context for each CPU during registration.
Spawned tasks have an 8 KiB stack and 512 bytes of saved FPU/SSE state.
Each context has a stable heap address so table growth preserves stack and
FPU pointers. Use `CpuMask::single(n)` to pin a task to logical CPU n.

User processes and threads have separate growable tables. The session
scheduler assigns individual ready threads to CPUs, including multiple
threads from a single address space. Syscalls and page faults serialize
within each process. Exit defers cleanup until all CPUs leave that process.

## SMP and load distribution

The SMP boot path in `src/smp.rs` reads the Multiboot2 ACPI RSDP, locates the
MADT, enables the local APIC, and starts available application processors.
The BSP calibrates the local APIC timer against HPET. After every online CPU
receives local interrupts, the BSP masks IRQ0. Each CPU wakes at 1 kHz and
runs the regular scheduler at 100 Hz. The user scheduler can also preempt
a running thread when the earliest timed wait expires. Without calibration
or verified local delivery, the PIT drives the BSP at about 100 Hz and the
BSP sends scheduling IPIs to online APs.

The implementation is limited by physical xAPIC addressing. IDs 0 through 254 are usable and
0xff is the broadcast destination. Each AP receives a kernel stack and an
interrupt stack at startup.

When a task is eligible on multiple CPUs, the scheduler prefers the CPU on
which it last ran to retain cache locality. It counts assigned tasks per CPU
and, when a CPU is more than one task busier than the least-loaded CPU, favors
tasks pinned to that CPU rather than taking additional shared-affinity tasks.
Tasks whose affinity pins them to one CPU cannot be moved elsewhere.

This is a simple task-count balancing heuristic. It does not measure CPU
utilization, task runtime, cache topology, or NUMA locality. CPUs without
usable ACPI/APIC support are not started; boot continues on the CPUs that did
come online.

## Synchronization and lifecycle limits

Scheduler state is protected by a global spinlock with local interrupts
disabled while held. Register CPUs before enabling scheduling interrupts.
`spawn` makes a task runnable; it will be selected at a later scheduling point.

The current API does not support task blocking, voluntary yielding, task
termination, priorities supplied by callers, or per-CPU run queues. Every
spawned task must continue running indefinitely. Keep task work safe to
preempt, and avoid holding unrelated locks across long operations.
