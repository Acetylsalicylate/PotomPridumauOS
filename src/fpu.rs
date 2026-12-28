use core::arch::{
    asm,
    x86_64::{__cpuid, __cpuid_count},
};
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, Ordering};

// Standard XSAVE layout for XCR0=7 only. Keep in sync with boot.asm.
#[repr(C, align(64))]
#[derive(Clone, Copy)]
pub(crate) struct FxState([MaybeUninit<u8>; 832]);

impl FxState {
    pub(crate) const fn initial() -> Self {
        // XRSTOR initializes absent components (XSTATE_BV=0). FXSAVE needs
        // explicit x87 and MXCSR defaults. Reserved bytes may stay unwritten.
        let mut bytes = [MaybeUninit::new(0); 832];
        bytes[0] = MaybeUninit::new(0x7f);
        bytes[1] = MaybeUninit::new(0x03);
        bytes[24] = MaybeUninit::new(0x80);
        bytes[25] = MaybeUninit::new(0x1f);
        Self(bytes)
    }
}

#[unsafe(no_mangle)]
static USE_XSAVE: AtomicBool = AtomicBool::new(false);

fn enable_avx() -> bool {
    let required = (1 << 26) | (1 << 28);
    if __cpuid(0).eax < 0xd
        || __cpuid(1).ecx & required != required
        || __cpuid_count(0xd, 0).eax & 7 != 7
    {
        return false;
    }
    let ymm = __cpuid_count(0xd, 2);
    if ymm.ebx != 576 || ymm.eax != 256 {
        return false;
    }
    unsafe {
        asm!("mov r8, cr4", "or r8, 1 << 18", "mov cr4, r8",
             "xsetbv", in("ecx") 0u32, in("edx") 0u32, in("eax") 7u32, out("r8") _,
             options(nostack));
    }
    true
}

pub(crate) fn init_boot_cpu() {
    let enabled = enable_avx();
    USE_XSAVE.store(enabled, Ordering::Release);
    let mode = if enabled { "XSAVE AVX" } else { "FXSAVE SSE" };
    crate::debug::log(crate::debug::Level::Info, format_args!("SIMD: {mode}"));
}

pub(crate) fn init_secondary() -> bool {
    // Never schedule a thread on a CPU that cannot restore the BSP format.
    !USE_XSAVE.load(Ordering::Acquire) || enable_avx()
}
