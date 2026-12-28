//! Каждый поток ведёт список использованных ключей TLS. Ссылки на следующие
//! ключи хранятся в самих записях, поэтому списку не нужна отдельная память.
use crate::sys::pal::{abi, process_abi::THREAD_SLOT};
use core::cell::Cell;
use core::ptr::null_mut;

pub type Key = &'static LazyKey;
type Destructor = unsafe extern "C" fn(*mut u8);
use core::sync::atomic::{AtomicPtr, Ordering};
const CHUNK: usize = 16;
// Pages live as long as the static key. Slots remain exclusive through cleanup.
struct Column<T> {
    cells: [T; CHUNK],
    next: AtomicPtr<Column<T>>,
}
unsafe impl<T: Send> Sync for Column<T> {}
impl<T> Column<T> {
    fn at(&self, i: usize, new: fn() -> Self) -> &T {
        let mut page = self;
        for _ in 0..i / CHUNK {
            let mut p = page.next.load(Ordering::Acquire);
            if p.is_null() {
                let candidate = Box::into_raw(Box::new(new()));
                p = match page.next.compare_exchange(
                    null_mut(),
                    candidate,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => candidate,
                    Err(other) => {
                        unsafe { drop(Box::from_raw(candidate)) };
                        other
                    }
                };
            }
            page = unsafe { &*p };
        }
        &page.cells[i % CHUNK]
    }
}
const fn heads() -> Column<Cell<Option<Key>>> {
    Column {
        cells: [const { Cell::new(None) }; CHUNK],
        next: AtomicPtr::new(null_mut()),
    }
}
static HEAD: Column<Cell<Option<Key>>> = heads();
pub struct LazyKey {
    dtor: Option<Destructor>,
    entries: Column<Entry>,
}
struct Entry {
    value: Cell<*mut u8>,
    next: Cell<Option<Key>>,
    linked: Cell<bool>,
}
unsafe impl Sync for LazyKey {}
fn slot() -> usize {
    let i = abi::syscall(THREAD_SLOT, 0, 0) as usize;
    if i == (-38isize) as usize { 0 } else { i }
}
const fn entries() -> Column<Entry> {
    Column {
        cells: [const {
            Entry {
                value: Cell::new(null_mut()),
                next: Cell::new(None),
                linked: Cell::new(false),
            }
        }; CHUNK],
        next: AtomicPtr::new(null_mut()),
    }
}
impl LazyKey {
    pub const fn new(dtor: Option<Destructor>) -> Self {
        Self {
            dtor,
            entries: entries(),
        }
    }
    pub fn force(&'static self) -> Key {
        self
    }
}
pub unsafe fn get(key: Key) -> *mut u8 {
    key.entries.at(slot(), entries).value.get()
}
pub unsafe fn set(key: Key, value: *mut u8) {
    let i = slot();
    let e = key.entries.at(i, entries);
    if !e.linked.replace(true) {
        e.next.set(HEAD.at(i, heads).replace(Some(key)));
    }
    e.value.set(value);
}
pub(crate) fn cleanup() {
    let i = slot();
    // Деструктор может инициализировать другой ключ, который мы уже прошли.
    // Повторяем обход, пока за полный проход не вызовем ни одного деструктора.
    loop {
        let mut cursor = HEAD.at(i, heads).get();
        let mut ran = false;
        while let Some(key) = cursor {
            let e = key.entries.at(i, entries);
            cursor = e.next.get();
            if let Some(dtor) = key.dtor {
                let value = e.value.replace(null_mut());
                if !value.is_null() {
                    unsafe { dtor(value) };
                    ran = true;
                }
            }
        }
        if !ran {
            break;
        }
    }
    crate::rt::thread_cleanup();
    while let Some(key) = HEAD.at(i, heads).take() {
        let e = key.entries.at(i, entries);
        e.value.set(null_mut());
        e.linked.set(false);
        HEAD.at(i, heads).set(e.next.take());
    }
}
