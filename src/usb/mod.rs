use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::debug::{self, Level};
use crate::pci;
use crate::timer;

mod xhci;

pub(crate) const IRQ_VECTOR: u8 = 0x51;
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);

#[unsafe(no_mangle)]
extern "C" fn xhci_irq_handler() {
    // All xHCI interrupters use one vector. Their event rings stay owned by
    // the boot CPU's USB service, including during synchronous transfers.
    INTERRUPTS.fetch_add(1, Ordering::Release);
    crate::smp::eoi_local();
}

pub(crate) struct Usb {
    controllers: Vec<xhci::Controller>,
    next_poll: u64,
    seen_interrupts: u64,
}

pub(crate) fn initialize() -> Usb {
    let mut usb = Usb {
        controllers: Vec::new(),
        next_poll: 0,
        seen_interrupts: INTERRUPTS.load(Ordering::Acquire),
    };
    pci::find_device(|device, interface| {
        if (device.class_code, device.subclass, interface) != (0x0c, 0x03, 0x30) {
            return false;
        }
        if usb.controllers.try_reserve(1).is_err() {
            debug::log(
                Level::Warn,
                format_args!("USB: cannot allocate controller list"),
            );
            return true;
        }
        match xhci::Controller::new(device) {
            Ok(controller) => usb.controllers.push(controller),
            Err(error) => debug::log(
                Level::Warn,
                format_args!(
                    "xHCI {:02x}:{:02x}.{}: {}",
                    device.bus, device.slot, device.func, error
                ),
            ),
        }
        false
    });
    usb.service(true, true);
    usb
}

impl Usb {
    pub(crate) fn poll(&mut self) {
        let interrupts = INTERRUPTS.load(Ordering::Acquire);
        let signaled = interrupts != self.seen_interrupts;
        self.seen_interrupts = interrupts;
        let polling = timer::ticks() >= self.next_poll;
        if polling {
            self.next_poll = timer::ticks() + 5;
        }
        if signaled || polling {
            self.service(signaled, polling);
        }
    }

    fn service(&mut self, signaled: bool, polling: bool) {
        let mut index = 0;
        while index < self.controllers.len() {
            let controller = &mut self.controllers[index];
            if !controller.needs_service(signaled, polling) {
                index += 1;
                continue;
            }
            match controller.poll() {
                Ok(()) => index += 1,
                Err(error) => {
                    controller.log(Level::Warn, format_args!("controller stopped: {}", error));
                    self.controllers.swap_remove(index).shutdown();
                }
            }
        }
    }
}
