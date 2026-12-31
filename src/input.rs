use crate::errno::Errno;
use core::cell::UnsafeCell;

use crate::debug::{self, Level};
use crate::gui_abi::{Event, KEY, KEY_EXTENDED, POINTER};
use crate::io::{inb, outb};
use crate::{keyboard, pic, vm};

const DATA: u16 = 0x60;
const STATUS: u16 = 0x64;
const OUTPUT_READY: u8 = 1;
const INPUT_BUSY: u8 = 2;
const AUXILIARY: u8 = 1 << 5;
const BAD_BYTE: u8 = (1 << 6) | (1 << 7);
const CAPACITY: usize = 128;

struct Input {
    enabled: bool,
    events: [Event; CAPACITY],
    head: usize,
    len: usize,
    mouse: Mouse,
}

struct Mouse {
    packet: [u8; 4],
    len: usize,
    packet_size: usize,
}

impl Mouse {
    fn byte(&mut self, byte: u8) -> Option<Event> {
        if self.len == 0 && byte & 8 == 0 {
            return None;
        }
        self.packet[self.len] = byte;
        self.len += 1;
        if self.len != self.packet_size {
            return None;
        }
        self.len = 0;
        let [flags, x, y, wheel] = self.packet;
        let delta = |byte, sign, overflow| {
            if flags & overflow != 0 {
                0
            } else {
                i32::from(byte) - if flags & sign == 0 { 0 } else { 256 }
            }
        };
        Some(Event {
            kind: POINTER,
            code: u32::from(flags & 7),
            value: if self.packet_size == 4 {
                -i32::from(((wheel << 4) as i8) >> 4)
            } else {
                0
            },
            x: delta(x, 0x10, 0x40),
            y: -delta(y, 0x20, 0x80),
        })
    }
}

impl Input {
    fn push(&mut self, event: Event) {
        if self.len == CAPACITY {
            self.head = (self.head + 1) % CAPACITY;
            self.len -= 1;
        }
        self.events[(self.head + self.len) % CAPACITY] = event;
        self.len += 1;
    }
}

struct InputCell(UnsafeCell<Input>);

// with_input serializes IRQ producers and readers on other CPUs.
unsafe impl Sync for InputCell {}

static INPUT: InputCell = InputCell(UnsafeCell::new(Input {
    enabled: false,
    events: [Event {
        kind: 0,
        code: 0,
        value: 0,
        x: 0,
        y: 0,
    }; CAPACITY],
    head: 0,
    len: 0,
    mouse: Mouse {
        packet: [0; 4],
        len: 0,
        packet_size: 3,
    },
}));

fn with_input<T>(operation: impl FnOnce(&mut Input) -> T) -> T {
    static LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    let _guard = crate::smp::lock(&LOCK);
    operation(unsafe { &mut *INPUT.0.get() })
}

pub(crate) fn initialize(graphics: bool) {
    flush_controller();
    if !graphics {
        return;
    }
    with_input(|input| input.enabled = true);
    let disabled = controller_write(STATUS, 0xad);
    let mouse = disabled.and_then(|()| initialize_mouse());
    if mouse.is_none() {
        let _ = controller_write(STATUS, 0xa7);
    }
    let keyboard = controller_write(STATUS, 0xae);
    if keyboard.is_none() {
        debug::log(
            Level::Warn,
            format_args!("PS/2 keyboard could not be re-enabled"),
        );
    }
    if let Some(packet_size) = mouse {
        with_input(|input| input.mouse.packet_size = packet_size);
        unsafe { pic::unmask_mouse() };
        debug::log(
            Level::Info,
            format_args!("PS/2 mouse enabled ({packet_size}-byte packets)"),
        );
    } else {
        debug::log(Level::Warn, format_args!("PS/2 mouse unavailable"));
    }
}

fn flush_controller() {
    for _ in 0..64 {
        if unsafe { inb(STATUS) } & OUTPUT_READY == 0 {
            break;
        }
        unsafe { inb(DATA) };
    }
}

fn controller_write(port: u16, byte: u8) -> Option<()> {
    for _ in 0..20_000 {
        if unsafe { inb(STATUS) } & INPUT_BUSY == 0 {
            unsafe { outb(port, byte) };
            return Some(());
        }
    }
    None
}

fn controller_read(auxiliary: bool) -> Option<u8> {
    for _ in 0..20_000 {
        let status = unsafe { inb(STATUS) };
        if status & OUTPUT_READY != 0 {
            let byte = unsafe { inb(DATA) };
            if (status & AUXILIARY != 0) == auxiliary && status & BAD_BYTE == 0 {
                return Some(byte);
            }
        }
    }
    None
}

fn mouse_command(byte: u8) -> Option<()> {
    for _ in 0..3 {
        controller_write(STATUS, 0xd4)?;
        controller_write(DATA, byte)?;
        match controller_read(true)? {
            0xfa => return Some(()),
            0xfe => {}
            _ => return None,
        }
    }
    None
}

fn initialize_mouse() -> Option<usize> {
    flush_controller();
    controller_write(STATUS, 0xa8)?;
    controller_write(STATUS, 0x20)?;
    let config = controller_read(false)?;
    controller_write(STATUS, 0x60)?;
    controller_write(DATA, config | 2)?;
    mouse_command(0xf6)?;
    for rate in [200, 100, 80] {
        mouse_command(0xf3)?;
        mouse_command(rate)?;
    }
    mouse_command(0xf2)?;
    let packet_size = match controller_read(true)? {
        0 => 3,
        3 => 4,
        _ => return None,
    };
    mouse_command(0xf4)?;
    Some(packet_size)
}

pub(crate) fn key(scancode: u8, extended: bool, text: Option<char>) -> bool {
    with_input(|input| {
        if input.enabled {
            input.push(Event {
                kind: KEY,
                code: u32::from(scancode & 0x7f) | if extended { KEY_EXTENDED } else { 0 },
                value: i32::from(scancode & 0x80 == 0),
                x: text.map_or(0, |ch| ch as i32),
                y: 0,
            });
        }
        input.enabled
    })
}

pub(crate) fn usb_pointer(buttons: u8, x: i32, y: i32) {
    with_input(|input| {
        if input.enabled {
            input.push(Event {
                kind: POINTER,
                code: u32::from(buttons),
                value: 0,
                x,
                y,
            });
        }
    });
}

fn controller_irq(irq: u8) {
    for _ in 0..64 {
        let status = unsafe { inb(STATUS) };
        if status & OUTPUT_READY == 0 {
            break;
        }
        let byte = unsafe { inb(DATA) };
        if status & AUXILIARY != 0 {
            with_input(|input| {
                if status & BAD_BYTE != 0 {
                    input.mouse.len = 0;
                } else if input.enabled
                    && let Some(event) = input.mouse.byte(byte)
                {
                    input.push(event);
                }
            });
        } else if status & BAD_BYTE == 0 {
            keyboard::scancode(byte);
        }
    }
    unsafe { pic::eoi(irq) };
}

#[unsafe(no_mangle)]
pub extern "C" fn keyboard_handler_inner() {
    controller_irq(1);
}

#[unsafe(no_mangle)]
pub extern "C" fn mouse_handler_inner() {
    controller_irq(12);
}

pub(crate) fn poll(address: u64, bytes: u64) -> i64 {
    with_input(|input| {
        if !input.enabled {
            return Errno::ENODEV.neg();
        }
        if bytes != size_of::<Event>() as u64 {
            return Errno::EINVAL.neg();
        }
        if !vm::user_buffer(address, bytes, true) {
            return Errno::EFAULT.neg();
        }
        if input.len == 0 {
            return 0;
        }
        unsafe { (address as *mut Event).write_unaligned(input.events[input.head]) };
        input.head = (input.head + 1) % CAPACITY;
        input.len -= 1;
        1
    })
}
