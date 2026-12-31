//! Contiguous DMA allocations and access through the kernel direct map.
use super::{Error, PAGE};
use crate::mem::{self, FrameBlock};
use crate::vm;
use core::ptr;

// Контроллеру передаём физический адрес блока. Драйвер обращается
// к тем же байтам через виртуальный адрес прямого отображения RAM.
pub(super) struct Dma {
    block: Option<FrameBlock>,
    address: u64,
}

impl Dma {
    pub(super) fn new(order: u8) -> Result<Self, Error> {
        let block = mem::allocate_block(order).map_err(|_| Error::Dma)?;
        let physical = block.start_address();
        let dma = Self {
            block: Some(block),
            address: vm::ram_address(physical),
        };
        dma.clear();
        Ok(dma)
    }

    pub(super) fn physical(&self) -> u64 {
        self.block.as_ref().unwrap().start_address()
    }

    fn check_range(&self, offset: usize, size: usize) {
        let capacity = self.block.as_ref().unwrap().frame_count() * PAGE;
        assert!(offset <= capacity && size <= capacity - offset);
    }

    // The caller owns the transfer until the producer publishes its TRB.
    pub(super) fn copy_from(&mut self, offset: usize, bytes: &[u8]) {
        self.check_range(offset, bytes.len());
        unsafe {
            ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                (self.address as *mut u8).add(offset),
                bytes.len(),
            )
        };
    }

    // Called only after observing a completion and the event ring acquire fence.
    pub(super) fn copy_to(&self, bytes: &mut [u8]) {
        self.check_range(0, bytes.len());
        unsafe {
            ptr::copy_nonoverlapping(self.address as *const u8, bytes.as_mut_ptr(), bytes.len())
        };
    }

    pub(super) fn clear(&self) {
        for offset in (0..self.block.as_ref().unwrap().frame_count() * PAGE).step_by(8) {
            self.write64(offset, 0);
        }
    }

    pub(super) fn read32(&self, offset: usize) -> u32 {
        self.check_range(offset, 4);
        assert!(offset.is_multiple_of(4));
        unsafe { ptr::read_volatile((self.address as usize + offset) as *const u32) }
    }

    pub(super) fn write32(&self, offset: usize, value: u32) {
        self.check_range(offset, 4);
        assert!(offset.is_multiple_of(4));
        unsafe { ptr::write_volatile((self.address as usize + offset) as *mut u32, value) };
    }

    pub(super) fn write64(&self, offset: usize, value: u64) {
        self.check_range(offset, 8);
        assert!(offset.is_multiple_of(8));
        unsafe { ptr::write_volatile((self.address as usize + offset) as *mut u64, value) };
    }
}

impl Drop for Dma {
    fn drop(&mut self) {
        if let Some(block) = self.block.take() {
            let _ = mem::free_block(block);
        }
    }
}
