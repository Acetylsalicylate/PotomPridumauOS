use super::*;

impl Thread {
    pub(super) fn new(
        tid: u64,
        rip: u64,
        rsp: u64,
        rdi: u64,
        rsi: u64,
        stack: Option<(u64, u64)>,
    ) -> Self {
        Self {
            owner: None,
            tid,
            stack,
            detached: false,
            state: State::Ready,
            fpu: FxState::initial(),
            frame: UserFrame {
                r15_through_rbp: [0; 9],
                rdi,
                rsi,
                rdx: 0,
                rcx: 0,
                rbx: 0,
                rax: 0,
                rip,
                cs: 0x1b,
                flags: 0x202,
                rsp,
                ss: 0x23,
            },
        }
    }
}

impl Process {
    fn running(&self) -> &Thread {
        self.threads[self.slot()].as_ref().unwrap()
    }
    pub(super) fn running_mut(&mut self) -> &mut Thread {
        let id = cpu();
        self.threads
            .iter_mut()
            .flatten()
            .find(|t| t.owner == Some(id))
            .unwrap()
    }
    fn slot(&self) -> usize {
        let id = cpu();
        self.threads
            .iter()
            .position(|t| t.as_ref().is_some_and(|t| t.owner == Some(id)))
            .unwrap()
    }

    pub(super) fn schedule(&mut self, now: u64) -> Option<usize> {
        for step in 1..=self.threads.len() {
            let i = (self.selected + step) % self.threads.len();
            let Some(t) = &mut self.threads[i] else {
                continue;
            };
            match t.state {
                State::Sleep(end) if now >= end => t.state = State::Ready,
                State::Word(_, end) if now >= end => {
                    t.frame.rax = 0;
                    t.state = State::Ready;
                }
                _ => {}
            }
            if matches!(t.state, State::Ready) {
                if t.owner.is_some() {
                    continue;
                }
                t.owner = Some(cpu());
                self.selected = i;
                return Some(i);
            }
        }
        None
    }

    pub(super) fn wake(&mut self, matches: impl Fn(State) -> bool, count: usize) -> usize {
        let mut woke = 0;
        for t in self.threads.iter_mut().flatten() {
            if woke == count {
                break;
            }
            if matches(t.state) {
                t.state = State::Ready;
                woke += 1;
            }
        }
        woke
    }

    fn start(&mut self, entry: u64, arg: u64, bytes: u64) -> Result<i64, Errno> {
        let slot = self
            .threads
            .iter()
            .position(Option::is_none)
            .unwrap_or(self.threads.len());
        if slot == self.threads.len() {
            self.threads.try_reserve(1).map_err(|_| Errno::ENOMEM)?;
            self.threads.push(None);
        }
        let tid = self.next_tid;
        if tid > i64::MAX as u64 {
            return Err(Errno::EAGAIN);
        }
        let (base, size) = self.space.as_ref().unwrap().reserve_stack(bytes)?;
        // По ABI SysV при входе в функцию на стеке уже лежит адрес возврата.
        // Оставляем под него 8 байт для выравнивания. Завершаться нужно через THREAD_END.
        self.threads[slot] = Some(Thread::new(
            tid,
            entry,
            base + size - 8,
            arg,
            0,
            Some((base, size)),
        ));
        self.next_tid += 1;
        Ok(tid as i64)
    }

    fn end(&mut self, status: i64) {
        // Мы уже на стеке ядра. Пользовательский стек можно освободить сразу,
        // даже если другой поток заберёт результат значительно позже.
        let index = self.slot();
        let mut t = self.threads[index].take().unwrap();
        t.owner = None;
        if let Some((base, size)) = t.stack.take() {
            self.space.as_ref().unwrap().release_stack(base, size);
        }
        if let Some(waiter) = self
            .threads
            .iter_mut()
            .flatten()
            .find(|w| matches!(w.state, State::Join(id) if id == t.tid))
        {
            // Возобновляем ожидающий поток сразу с результатом THREAD_JOIN в RAX.
            waiter.frame.rax = status as u64;
            waiter.state = State::Ready;
        } else if !t.detached {
            t.state = State::Done(status);
            self.threads[index] = Some(t);
        }
        if self
            .threads
            .iter()
            .flatten()
            .all(|w| matches!(w.state, State::Done(_)))
        {
            self.status.get_or_insert(status);
        }
    }

    // None означает, что вызывающий поток должен уснуть в состоянии Join.
    // Пока он ждёт, забрать результат или отказаться от него больше никто не может.
    fn collect(&mut self, id: u64, release: bool) -> Option<i64> {
        if !release && id == self.running().tid {
            return Some(Errno::EDEADLK.neg());
        }
        if self
            .threads
            .iter()
            .flatten()
            .any(|w| matches!(w.state, State::Join(key) if key == id))
        {
            return Some(Errno::EBUSY.neg());
        }
        let Some(slot) = self
            .threads
            .iter_mut()
            .find(|s| s.as_ref().is_some_and(|t| t.tid == id))
        else {
            return Some(Errno::ESRCH.neg());
        };
        let t = slot.as_mut().unwrap();
        if t.detached {
            return Some(Errno::EINVAL.neg());
        }
        if let State::Done(status) = t.state {
            *slot = None;
            return Some(if release { 0 } else { status });
        }
        if release {
            t.detached = true;
            Some(0)
        } else {
            None
        }
    }
}

pub(crate) fn thread_call(frame: &mut UserFrame, fpu: &FxState) -> i64 {
    let (a, b, c) = (frame.rdi, frame.rsi, frame.rdx);
    match frame.rax {
        abi::THREAD_START => {
            if !vm::user_entry(a) {
                return Errno::EFAULT.neg();
            }
            with_session(|s| s.current().start(a, b, c)).unwrap_or_else(Errno::neg)
        }
        abi::THREAD_END => {
            with_session(|s| s.current().end(i64::from(a as u32)));
            unsafe { user_leave(0) }
        }
        abi::THREAD_JOIN | abi::THREAD_RELEASE => {
            let release = frame.rax == abi::THREAD_RELEASE;
            if let Some(result) = with_session(|s| s.current().collect(a, release)) {
                return result;
            }
            suspend(frame, fpu, State::Join(a))
        }
        abi::THREAD_ID => with_session(|s| s.current().running().tid as i64),
        abi::THREAD_SLOT => with_session(|s| s.current().slot() as i64),
        abi::THREAD_YIELD => {
            frame.rax = 0;
            suspend(frame, fpu, State::Ready)
        }
        abi::WAIT_WORD => {
            if !a.is_multiple_of(4) || !vm::user_buffer(a, 4, false) {
                return Errno::EFAULT.neg();
            }
            // No sibling can signal until this CPU relinquishes the process.
            let word = unsafe { &*(a as *const core::sync::atomic::AtomicU32) };
            if word.load(core::sync::atomic::Ordering::Relaxed) != b as u32 {
                return 1;
            }
            if c == 0 {
                return 0;
            }
            let end = if c == u64::MAX {
                c
            } else {
                timer::ticks()
                    .saturating_add(timer::sleep_ticks(core::time::Duration::from_nanos(c)))
            };
            frame.rax = 1;
            suspend(frame, fpu, State::Word(a, end))
        }
        abi::SIGNAL_WORD => with_session(|s| {
            s.current().wake(
                |state| matches!(state, State::Word(key, _) if key == a),
                b as usize,
            ) as i64
        }),
        _ => Errno::ENOSYS.neg(),
    }
}
