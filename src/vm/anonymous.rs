//! The per-process kernel gate serializes mapping changes and demand faults.
use super::*;
use core::sync::atomic::AtomicPtr;

// Synchronous RUN can nest. Desktop threads can share a space across CPUs.
static ACTIVE: [AtomicPtr<UserSpace>; crate::scheduler::MAX_CPUS] =
    [const { AtomicPtr::new(core::ptr::null_mut()) }; crate::scheduler::MAX_CPUS];
pub(crate) fn active_on(cpu: usize, space: &UserSpace) -> bool {
    core::ptr::eq(ACTIVE[cpu].load(Ordering::SeqCst), space)
}
fn active() -> &'static AtomicPtr<UserSpace> {
    &ACTIVE[crate::smp::current_cpu_index().unwrap_or(0)]
}

pub(crate) fn run_direct<T>(space: &UserSpace, run: impl FnOnce() -> T) -> T {
    // Вложенный RUN временно меняет активное пространство. После выхода
    // дочерней программы обработчик ошибок страниц снова обслуживает родителя.
    let previous = active().swap(core::ptr::from_ref(space).cast_mut(), Ordering::SeqCst);
    let result = run();
    active().store(previous, Ordering::SeqCst);
    result
}

pub(crate) fn with_active_space<T>(f: impl FnOnce(&UserSpace) -> T) -> T {
    let direct = active().load(Ordering::Relaxed);
    assert!(!direct.is_null());
    // run_direct retains the address space until this CPU restores kernel CR3.
    unsafe { f(&*direct) }
}

#[derive(Clone, Copy)]
// Полуоткрытые интервалы [start, end) отсортированы и не пересекаются.
// Они описывают права доступа даже до выделения первого фрейма.
pub(super) struct Region {
    start: u64,
    end: u64,
    prot: u64,
}

// Bound metadata to 96 KiB of live regions per process.
const MAX_REGIONS: usize = 4096;

fn rounded(length: u64) -> Option<u64> {
    (length != 0).then_some(length.checked_add(PAGE_MASK)? & !PAGE_MASK)
}

// Внутренняя метка ядра. Нижняя страница стека остаётся недоступной,
// чтобы обращение к ней при переполнении вызвало страничное исключение.
const THREAD_STACK: u64 = 7;
impl UserSpace {
    pub(crate) fn mmap(&self, hint: u64, length: u64, prot: u64, flags: u64) -> Result<u64, Errno> {
        let Some(size) = rounded(length) else {
            return Err(Errno::EINVAL);
        };
        // MAP_PRIVATE | MAP_ANONYMOUS. x86 cannot enforce write-only pages.
        if flags != 0x22 || !matches!(prot, 0 | 1 | 3) {
            return Err(Errno::EOPNOTSUPP);
        }
        if size > SHARED_BASE - MMAP_BASE {
            return Err(Errno::ENOMEM);
        }
        self.reserve(hint, size, prot)
    }

    pub(crate) fn reserve_stack(&self, bytes: u64) -> Result<(u64, u64), Errno> {
        let size = rounded(bytes)
            .and_then(|n| n.checked_add(PAGE_SIZE as u64))
            .filter(|&n| n <= SHARED_BASE - MMAP_BASE)
            .ok_or(Errno::EINVAL)?;
        Ok((self.reserve(0, size, THREAD_STACK)?, size))
    }

    fn reserve(&self, hint: u64, size: u64, prot: u64) -> Result<u64, Errno> {
        let mut ranges = self.regions.borrow_mut();
        let hint = hint & !PAGE_MASK;
        let mut start = MMAP_BASE;
        if (MMAP_BASE..=SHARED_BASE - size).contains(&hint)
            && ranges
                .iter()
                .all(|r| r.end <= hint || r.start >= hint + size)
        {
            start = hint;
        } else {
            for r in ranges.iter() {
                if r.start - start >= size {
                    break;
                }
                start = r.end;
            }
        }
        if start > SHARED_BASE - size {
            return Err(Errno::ENOMEM);
        }
        let end = start + size;
        let index = ranges.partition_point(|r| r.end <= start);
        // Заполнение промежутка может соединить сразу два региона. Проверяем
        // это до применения лимита, поскольку объединение освобождает запись.
        // У каждого стека своя защитная страница и свой срок жизни.
        // Слияние соседних стеков уничтожило бы границу между ними.
        let left = prot != THREAD_STACK
            && index > 0
            && ranges[index - 1].end == start
            && ranges[index - 1].prot == prot;
        let right = prot != THREAD_STACK
            && ranges
                .get(index)
                .is_some_and(|r| r.start == end && r.prot == prot);
        match (left, right) {
            (true, true) => {
                let next = ranges.remove(index);
                ranges[index - 1].end = next.end;
            }
            (true, false) => ranges[index - 1].end = end,
            (false, true) => ranges[index].start = start,
            (false, false) => {
                if ranges.len() >= MAX_REGIONS || ranges.try_reserve(1).is_err() {
                    return Err(Errno::ENOMEM);
                }
                ranges.insert(index, Region { start, end, prot });
            }
        }
        Ok(start)
    }

    pub(crate) fn munmap(&self, start: u64, length: u64) -> Result<(), Errno> {
        self.unmap_region(start, length, false)
    }
    pub(crate) fn release_stack(&self, base: u64, size: u64) {
        self.unmap_region(base, size, true)
            .expect("reserved worker stack");
    }
    fn unmap_region(&self, start: u64, length: u64, stack: bool) -> Result<(), Errno> {
        let Some(size) = rounded(length) else {
            return Err(Errno::EINVAL);
        };
        if !(MMAP_BASE..SHARED_BASE).contains(&start)
            || start & PAGE_MASK != 0
            || size > SHARED_BASE - start
        {
            return Err(Errno::EINVAL);
        }
        let end = start + size;
        let mut ranges = self.regions.borrow_mut();
        // Из пересекающихся регионов только крайние могут сохраниться частично.
        // Если разрезаем один регион надвое, заранее резервируем место под вторую часть.
        let first = ranges.partition_point(|r| r.end <= start);
        let last = ranges.partition_point(|r| r.start < end);
        if !stack && ranges[first..last].iter().any(|r| r.prot == THREAD_STACK) {
            return Err(Errno::EBUSY);
        }
        if first == last {
            return Ok(());
        }
        let left = ranges[first];
        let right = ranges[last - 1];
        if last == first + 1 && left.start < start && left.end > end {
            if ranges.len() >= MAX_REGIONS || ranges.try_reserve(1).is_err() {
                return Err(Errno::ENOMEM);
            }
            ranges[first].end = start;
            ranges.insert(last, Region { start: end, ..left });
        } else {
            let mut from = first;
            let mut to = last;
            if left.start < start {
                ranges[first].end = start;
                from += 1;
            }
            if right.end > end {
                ranges[last - 1].start = end;
                to -= 1;
            }
            ranges.drain(from..to);
        }
        // Walk only populated leaf tables. Each directory covers 2 MiB.
        for d in page_table_indexes(start)[2]..=page_table_indexes(end - 1)[2] {
            let entry = read_entry(self.tables[2], d).unwrap();
            if entry & PRESENT == 0 {
                continue;
            }
            let table = entry & PAGE_TABLE_ADDRESS_MASK;
            let base = USER_BASE + ((d as u64) << 21);
            for page in (start.max(base)..end.min(base + (1 << 21))).step_by(PAGE_SIZE) {
                let i = page_table_indexes(page)[3];
                let pte = read_entry(table, i).unwrap();
                if pte & PRESENT != 0 {
                    debug_assert_eq!(pte & SHARED_USER_FRAME, 0);
                    write_entry(table, i, 0).unwrap();
                    invalidate_page(page);
                    crate::smp::shootdown_user(page, self);
                    mem::free_frame(pte & PAGE_TABLE_ADDRESS_MASK).expect("anonymous page");
                    self.private_pages.fetch_sub(1, Ordering::Relaxed);
                }
            }
            if (0..ENTRY_COUNT).all(|i| read_entry(table, i).unwrap() == 0) {
                write_entry(self.tables[2], d, 0).unwrap();
                invalidate_page(base);
                crate::smp::shootdown_user(base, self);
                mem::free_frame(table).expect("empty leaf table");
            }
        }
        Ok(())
    }
}

pub(crate) fn resolve_user_page(address: u64, write: bool) -> bool {
    let page = address & !PAGE_MASK;
    if !(MMAP_BASE..SHARED_BASE).contains(&page) && !(STACK_START..USER_END).contains(&page) {
        return false;
    }
    with_active_space(|space| {
        // При несовпадении CR3 новая страница попала бы в другое адресное пространство.
        if space.root() != read_cr3() & PAGE_TABLE_ADDRESS_MASK {
            return false;
        }
        let writable = if page >= STACK_START {
            true
        } else {
            let ranges = space.regions.borrow();
            let i = ranges.partition_point(|r| r.end <= page);
            let Some(r) = ranges.get(i) else { return false };
            if page < r.start || r.prot == 0 || (r.prot == THREAD_STACK && page == r.start) {
                return false;
            }
            r.prot & 2 != 0
        };
        if (write && !writable) || space.map(page, &[], writable, false).is_err() {
            return false;
        }
        invalidate_page(page);
        true
    })
}
