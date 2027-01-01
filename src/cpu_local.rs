use core::arch::{asm, x86_64::__cpuid};
use crate::interrupts::tss::TSS;

const CPUID_SUPPORTS_FSGSBASE: u32 = 1 << 0;
const CR4_FSGSBASE: u64            = 1 << 16;

struct CpuLocal {
    cpu_id: u32,
    tss: TSS,
}

impl CpuLocal {
    fn supports_fsgsbase_extension() -> bool {
        let res = __cpuid(0x7);
        res.ebx & CPUID_SUPPORTS_FSGSBASE != 0
    }

    pub unsafe fn init_for_core(cpu_id: u32) -> &'static mut Self {
        todo!();
    }

    // TODO: should i just have a simple structure for registers like CR4 so i don't have to do
    //       this kind of thing everywhere i want to enable a CPU feature?? like a have for CR3
    unsafe fn enable_fsgsbase_extension() {
        let mut cr4: u64;
        unsafe {
            asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags));
        }

        cr4 |= CR4_FSGSBASE;
        unsafe {
            asm!("mov cr4, {}", in(reg) cr4, options(nomem, nostack, preserves_flags));
        }
    }

    /// Sets the current core's CPU local structure.
    unsafe fn set(local: &'static mut Self) {
        let ptr = local as *mut Self as u64;
        unsafe {
            asm!("wrgsbase {}", in(reg) ptr, options(nomem, nostack, preserves_flags));
        }
    }

    /// Returns a pointer to the current core's CPU local structure.
    fn get() -> *mut Self {
        let ptr: u64;
        unsafe {
            asm!("rdgsbase {}", out(reg) ptr, options(nomem, nostack, preserves_flags));
        }

        ptr as *mut Self
    }
}
