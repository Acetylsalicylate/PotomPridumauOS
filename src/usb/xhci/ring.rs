//! Transfer request blocks and producer cycle management.
use super::Dma;
use core::sync::atomic::{Ordering, fence};

#[derive(Clone, Copy)]
pub(super) struct Trb {
    pub(super) parameter: u64,
    pub(super) status: u32,
    pub(super) control: u32,
}

impl Trb {
    pub(super) fn new(kind: u32, parameter: u64, status: u32, flags: u32) -> Self {
        Self {
            parameter,
            status,
            control: (kind << 10) | flags,
        }
    }

    pub(super) fn kind(self) -> u32 {
        (self.control >> 10) & 0x3f
    }

    pub(super) fn completion(self) -> u8 {
        (self.status >> 24) as u8
    }

    pub(super) fn slot(self) -> u8 {
        (self.control >> 24) as u8
    }
}

pub(super) struct Producer {
    index: usize,
    cycle: bool,
}

impl Producer {
    pub(super) fn new() -> Self {
        Self {
            index: 0,
            cycle: true,
        }
    }

    pub(super) fn index(&self) -> usize {
        self.index
    }

    pub(super) fn dequeue(&self, dma: &Dma, base: usize) -> u64 {
        (dma.physical() + (base + self.index * 16) as u64) | u64::from(self.cycle)
    }

    // Callers reserve enough free entries. Publish the first TRB last, so
    // the controller never encounters a partially written control transfer.
    pub(super) fn submit<const N: usize>(
        &mut self,
        dma: &Dma,
        base: usize,
        count: usize,
        trbs: [Trb; N],
    ) -> [u64; N] {
        let start = base + self.index * 16;
        let first_cycle = self.cycle;
        let mut addresses = [0; N];
        for (number, trb) in trbs.into_iter().enumerate() {
            let offset = base + self.index * 16;
            addresses[number] = dma.physical() + offset as u64;
            Self::write(dma, offset, trb, self.cycle ^ (number == 0));
            self.index += 1;
            // Последняя позиция занята Link TRB. При переходе к началу кольца
            // меняем бит цикла, чтобы отличать новые дескрипторы от уже обработанных.
            if self.index == count - 1 {
                let link = Trb::new(6, dma.physical() + base as u64, 0, 1 << 1);
                Self::write(dma, base + self.index * 16, link, self.cycle);
                self.index = 0;
                self.cycle = !self.cycle;
            }
        }
        fence(Ordering::Release);
        dma.write32(start + 12, trbs[0].control | u32::from(first_cycle));
        addresses
    }

    fn write(dma: &Dma, offset: usize, trb: Trb, cycle: bool) {
        dma.write64(offset, trb.parameter);
        dma.write32(offset + 8, trb.status);
        dma.write32(offset + 12, trb.control | u32::from(cycle));
    }
}
