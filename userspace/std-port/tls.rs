//! Каждый поток ведёт список использованных ключей TLS. Ссылки на следующие
//! ключи хранятся в самих записях, поэтому списку не нужна отдельная память.
use crate::sys::pal::{
    abi,
    process_abi::{THREAD_LIMIT, THREAD_SLOT},
};
use core::cell::Cell;
use core::ptr::null_mut;

pub type Key = &'static LazyKey;
type Destructor = unsafe extern "C" fn(*mut u8);
struct Column<T>([Cell<T>; THREAD_LIMIT]);
// Только владелец слота обращается к своей ячейке. Ядро передаёт слот
// следующему потоку только после завершения предыдущего.
unsafe impl<T: Send> Sync for Column<T> {}
static HEAD: Column<Option<Key>> = Column([const { Cell::new(None) }; THREAD_LIMIT]);
pub struct LazyKey {
    dtor: Option<Destructor>,
    entries: [Entry; THREAD_LIMIT],
}
struct Entry {
    value: Cell<*mut u8>,
    next: Cell<Option<Key>>,
    linked: Cell<bool>,
}
unsafe impl Sync for LazyKey {}
fn slot() -> usize {
    let i = abi::syscall(THREAD_SLOT, 0, 0) as usize;
    // В синхронном режиме RUN единственный поток использует нулевой слот.
    if i < THREAD_LIMIT { i } else { 0 }
}
impl LazyKey {
    pub const fn new(dtor: Option<Destructor>) -> Self {
        Self {
            dtor,
            entries: [const {
                Entry {
                    value: Cell::new(null_mut()),
                    next: Cell::new(None),
                    linked: Cell::new(false),
                }
            }; THREAD_LIMIT],
        }
    }
    pub fn force(&'static self) -> Key {
        self
    }
}
pub unsafe fn get(key: Key) -> *mut u8 {
    key.entries[slot()].value.get()
}
pub unsafe fn set(key: Key, value: *mut u8) {
    let i = slot();
    let e = &key.entries[i];
    if !e.linked.replace(true) {
        e.next.set(HEAD.0[i].replace(Some(key)));
    }
    e.value.set(value);
}
pub(crate) fn cleanup() {
    let i = slot();
    // Деструктор может инициализировать другой ключ, который мы уже прошли.
    // Повторяем обход, пока за полный проход не вызовем ни одного деструктора.
    loop {
        let mut cursor = HEAD.0[i].get();
        let mut ran = false;
        while let Some(key) = cursor {
            let e = &key.entries[i];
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
    while let Some(key) = HEAD.0[i].take() {
        let e = &key.entries[i];
        e.value.set(null_mut());
        e.linked.set(false);
        HEAD.0[i].set(e.next.take());
    }
}
