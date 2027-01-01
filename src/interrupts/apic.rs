// https://wiki.osdev.org/APIC

use core::arch::x86_64::__cpuid;
use core::arch::asm;

// TODO: what about remapping interrupts to avoid the cpu exceptions??
// TODO: how to properly disable the legacy PICs??

// CPUID APIC related flags
const CPUID_SUPPORTS_APIC: u32   = 1 << 9;
const CPUID_SUPPORTS_X2APIC: u32 = 1 << 21;

// MSR base address ans control bits
const APIC_BASE_MSR: u32      = 0x1B;
const X2APIC_ENABLE: u64      = 1 << 10;
const LOCAL_APIC_ENABLE: u64  = 1 << 11;

// x2APIC MSR addresses (base 0x800)
const X2APIC_SIVR_ADDR: u32   = 0x8F0;

// SIVR flags
const X2APIC_SIVR_ENABLE: u64 = 1 << 8;

// https://wiki.osdev.org/Model_Specific_Registers#Reading_and_Writing_MSRs
unsafe fn rdmsr(msr: u32) -> u64 {
    let lo: u32;
    let hi: u32;

    unsafe {
        asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nostack, nomem, preserves_flags));
    }

    ((hi as u64) << 32) | (lo as u64)
}

// https://wiki.osdev.org/Model_Specific_Registers#Reading_and_Writing_MSRs
unsafe fn wrmsr(msr: u32, value: u64) {
    let lo = value as u32;
    let hi = (value >> 32) as u32;

    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") lo, in("edx") hi, options(nomem, nostack, preserves_flags));
    }
}

struct X2Apic;

impl X2Apic {
    // https://wiki.osdev.org/APIC#Detection
    fn is_supported() -> bool {
        let res = __cpuid(0x1);
        let has_apic = res.edx & CPUID_SUPPORTS_APIC != 0;
        let supports_x2apic = res.ecx & CPUID_SUPPORTS_X2APIC != 0;

        has_apic && supports_x2apic
    }

    unsafe fn init(&self) {
        if !Self::is_supported() {
            unimplemented!("add error enum for x2apic errors");
        }

        // enable the APIC in the newest x2APIC mode
        let mut apic_base = rdmsr(APIC_BASE_MSR);
        apic_base |= LOCAL_APIC_ENABLE | X2APIC_ENABLE;
        wrmsr(APIC_BASE_MSR, apic_base);

        // configure the Spurious Interrupt Vector Register
        let mut x2apic_sivr = rdmsr(X2APIC_SIVR_ADDR);
        x2apic_sivr |= X2APIC_SIVR_ENABLE | 0xFF; // TODO: do i just leave the SIVR as 0xFF??
        wrmsr(X2APIC_SIVR_ADDR, x2apic_sivr);
    }
}
